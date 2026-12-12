//! The boundary detector on real files in a scratch dir, through the typed
//! forms the host moves to, plus the `std::path` forms it still calls (on Unix,
//! where callers hand them POSIX text).

use super::*;
use crate::testing::at;
use cmdr_fs::app_path::RelativeAppPath;
use cmdr_fs::testing::AppTestDir;

/// A scratch dir holding `name` with `bytes`, and that file's app path.
fn on_disk(name: &str, bytes: &[u8]) -> (AppTestDir, AppPathBuf) {
    let dir = AppTestDir::new("archive-boundary");
    std::fs::write(dir.native().join(name), bytes).expect("write the file");
    let path = at(dir.app_path(), name);
    (dir, path)
}

fn relative(text: &str) -> RelativeAppPathBuf {
    RelativeAppPath::new(text).expect("a relative path").to_owned()
}

#[test]
fn confirm_accepts_a_real_zip_file() {
    // A minimal but valid start-of-file zip signature is enough for the magic
    // check (which reads only the first four bytes).
    let (_dir, zip) = on_disk("real.zip", b"PK\x03\x04rest-of-archive");

    let (got_zip, got_inner) = confirm_archive_boundary_at(&at(&zip, "inner/a.txt")).expect("confirmed boundary");
    assert_eq!(got_zip, zip);
    assert_eq!(got_inner, relative("inner/a.txt"));
}

#[test]
fn confirm_rejects_a_real_directory_named_like_an_archive() {
    // A directory literally named `foo.zip` must lose to normal directory
    // navigation, never route into an archive volume.
    let dir = AppTestDir::new("archive-boundary");
    std::fs::create_dir_all(dir.native().join("foo.zip").join("sub")).expect("create dir named foo.zip");
    let sub = at(dir.app_path(), "foo.zip/sub");

    assert!(confirm_archive_boundary_at(&sub).is_none());
    assert!(!path_crosses_archive_boundary_at(&sub));
}

#[test]
fn confirm_rejects_a_mislabeled_non_zip_file() {
    let (_dir, mislabeled) = on_disk("notreally.zip", b"this is plain text, not a zip");

    assert!(confirm_archive_boundary_at(&at(&mislabeled, "inner")).is_none());
}

#[test]
fn inside_archive_distinguishes_the_zip_file_itself_from_its_contents() {
    let (dir, zip) = on_disk("real.zip", b"PK\x03\x04rest-of-archive");

    // A path INSIDE the archive is "inside"...
    assert!(path_is_inside_archive_at(&at(&zip, "inner/a.txt")));
    // ...but the `.zip` file ITSELF is NOT inside — it's a regular file, even
    // though it DOES "cross" a boundary (navigation enters it).
    assert!(!path_is_inside_archive_at(&zip));
    assert!(path_crosses_archive_boundary_at(&zip));
    // A plain non-archive path is neither.
    assert!(!path_is_inside_archive_at(dir.app_path()));
    assert!(!path_crosses_archive_boundary_at(dir.app_path()));
}

#[test]
fn targets_archive_file_true_for_a_real_file_named_like_an_archive() {
    // A mislabeled file (no zip magic) still counts: browsing it failed because
    // it isn't a real archive, which is the "unreadable archive" case.
    let (_dir, mislabeled) = on_disk("notreally.zip", b"plain text");
    assert!(path_targets_archive_file_at(&mislabeled));
    assert!(path_targets_archive_file_at(&at(&mislabeled, "inner")));
}

#[test]
fn targets_archive_file_false_for_a_directory_or_a_non_archive_path() {
    let dir = AppTestDir::new("archive-boundary");
    // A real directory named like an archive lists normally, so it's not the case.
    std::fs::create_dir(dir.native().join("foo.zip")).expect("create dir named foo.zip");
    assert!(!path_targets_archive_file_at(&at(dir.app_path(), "foo.zip")));
    // No archive-extension component at all.
    assert!(!path_targets_archive_file_at(&at(dir.app_path(), "plain/folder")));
    // Archive-extension name that doesn't exist on disk.
    assert!(!path_targets_archive_file_at(&at(dir.app_path(), "ghost.zip")));
}

#[test]
fn confirm_is_none_when_the_archive_component_does_not_exist() {
    let dir = AppTestDir::new("archive-boundary");
    assert!(confirm_archive_boundary_at(&at(dir.app_path(), "ghost.zip/inner")).is_none());
}

// ---- Multi-format extension + magic ------------------------------------

#[test]
fn extension_check_recognizes_the_tar_family_and_7z() {
    for name in [
        "a.tar",
        "a.tar.gz",
        "a.tgz",
        "a.tar.xz",
        "a.txz",
        "a.tar.bz2",
        "a.tbz2",
        "a.tar.zst",
        "a.tzst",
        "a.7z",
        "a.TAR.GZ",
    ] {
        assert!(has_supported_archive_extension(name), "{name} should be an archive");
    }
    // A single compressed file browses too, as a folder holding the one file.
    for name in ["notes.txt.gz", "data.zst", "a.bz2", "a.xz", "a.lz4", "a.br", "a.Z"] {
        assert!(has_supported_archive_extension(name), "{name} should browse");
    }
}

#[test]
fn confirm_matches_each_single_compressed_files_magic() {
    use crate::test_fixtures::compressed_fixture;
    for name in [
        "notes.txt.gz",
        "notes.txt.bz2",
        "notes.txt.xz",
        "notes.txt.zst",
        "notes.txt.lz4",
        "notes.txt.br",
        "notes.txt.Z",
    ] {
        let (_dir, real) = on_disk(name, compressed_fixture(name));
        assert!(confirm_archive_boundary_at(&at(&real, "notes.txt")).is_some(), "{name}");
        // The same name over bytes that aren't that format doesn't route.
        let (_fake_dir, fake) = on_disk(name, b"plain text, definitely not compressed at all");
        assert!(
            confirm_archive_boundary_at(&at(&fake, "notes.txt")).is_none(),
            "{name} mislabeled"
        );
    }
    // A tar's codec magic doesn't stand in for another single-file codec's.
    let (_dir, swapped) = on_disk("notes.txt.xz", compressed_fixture("notes.txt.gz"));
    assert!(confirm_archive_boundary_at(&at(&swapped, "notes.txt")).is_none());
}

#[test]
fn the_brotli_confirm_decodes_its_prefix() {
    // Brotli has no signature, so the confirm decodes: a valid prefix (even cut
    // short) passes, an empty file and garbage don't.
    let real = crate::test_fixtures::compressed_fixture("notes.txt.br");
    assert!(bytes_match_archive_magic(
        ArchiveFormat::Compressed(Compression::Brotli),
        real
    ));
    assert!(bytes_match_archive_magic(
        ArchiveFormat::Compressed(Compression::Brotli),
        &real[..real.len() / 2]
    ));
    assert!(!bytes_match_archive_magic(
        ArchiveFormat::Compressed(Compression::Brotli),
        &[]
    ));
    assert!(!bytes_match_archive_magic(
        ArchiveFormat::Compressed(Compression::Brotli),
        b"#!/bin/sh\necho this is a shell script\n"
    ));
}

#[test]
fn confirm_matches_per_format_magic() {
    // A plain tar has no offset-0 magic; ustar sits at 257.
    let mut tar_bytes = vec![0u8; 512];
    tar_bytes[257..262].copy_from_slice(b"ustar");
    let (_tar_dir, tar) = on_disk("real.tar", &tar_bytes);
    assert!(confirm_archive_boundary_at(&at(&tar, "inner")).is_some());

    // gzip-wrapped tar.
    let (_tgz_dir, tgz) = on_disk("real.tar.gz", &[0x1f, 0x8b, 0x08, 0x00]);
    let (zip, inner) = confirm_archive_boundary_at(&at(&tgz, "d/f.txt")).expect("tgz boundary");
    assert_eq!(zip, tgz);
    assert_eq!(inner, relative("d/f.txt"));

    // 7z magic.
    let (_sevenz_dir, sevenz) = on_disk("real.7z", &[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c, 0x00]);
    assert!(confirm_archive_boundary_at(&at(&sevenz, "x")).is_some());
}

#[test]
fn an_lzh_confirms_by_its_member_header_at_every_level() {
    use crate::test_fixtures::{LhaFixtureMember, lha_archive, lha_fixture};
    for level in 0..=3 {
        let bytes = lha_archive(level, &[LhaFixtureMember::file("a.txt", b"abc", "-lh5-")]);
        let (_dir, lzh) = on_disk("real.lzh", &bytes);
        assert!(
            confirm_archive_boundary_at(&at(&lzh, "a.txt")).is_some(),
            "level {level}"
        );
    }
    let (_dir, lha) = on_disk("real.LHA", lha_fixture("header0"));
    assert!(confirm_archive_boundary_at(&at(&lha, "file1")).is_some());
    // A mislabeled file isn't routed.
    let (_dir, fake) = on_disk("fake.lzh", b"plain text that only looks like an archive by name");
    assert!(confirm_archive_boundary_at(&at(&fake, "x")).is_none());
}

#[test]
fn rar_magic_matches_rar5_and_rar4_and_nothing_older() {
    use crate::read::ArchiveFormat;
    let rar5 = [0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x01, 0x00, 0x33];
    let rar4 = [0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x00, 0xcf];
    assert!(bytes_match_archive_magic(ArchiveFormat::Rar, &rar5));
    assert!(bytes_match_archive_magic(ArchiveFormat::Rar, &rar4));
    // RAR 1.4's `RE~^`, an unknown future version byte, a truncated signature, and
    // a zip all decline.
    assert!(!bytes_match_archive_magic(ArchiveFormat::Rar, b"RE~^\x00\x00\x00\x00"));
    assert!(!bytes_match_archive_magic(
        ArchiveFormat::Rar,
        &[0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x02, 0x00]
    ));
    assert!(!bytes_match_archive_magic(ArchiveFormat::Rar, &rar5[..6]));
    assert!(!bytes_match_archive_magic(ArchiveFormat::Rar, b"PK\x03\x04"));

    // And on disk, through the confirm: a real `.rar` and `.cbr` route, a
    // mislabeled one doesn't.
    let (_rar_dir, rar) = on_disk("real.rar", &rar5);
    assert!(confirm_archive_boundary_at(&at(&rar, "x")).is_some());
    let (_cbr_dir, cbr) = on_disk("issue_1.cbr", &rar4);
    assert!(confirm_archive_boundary_at(&at(&cbr, "x")).is_some());
    let (_fake_dir, fake) = on_disk("fake.rar", b"plain text, not a rar");
    assert!(confirm_archive_boundary_at(&at(&fake, "x")).is_none());
}

#[test]
fn a_cab_confirms_by_its_header_and_a_mislabeled_one_doesnt() {
    use crate::test_fixtures::cab_fixture;
    for fixture in ["1", "2", "3", "gcab-mszip"] {
        let (_dir, cab) = on_disk("real.cab", cab_fixture(fixture));
        assert!(confirm_archive_boundary_at(&at(&cab, "x")).is_some(), "{fixture}");
    }
    let (_dir, upper) = on_disk("SETUP.CAB", cab_fixture("1"));
    assert!(confirm_archive_boundary_at(&at(&upper, "x")).is_some());
    let (_dir, fake) = on_disk("fake.cab", b"plain text that only looks like an archive by name");
    assert!(confirm_archive_boundary_at(&at(&fake, "x")).is_none());
}

#[test]
fn an_lz4_brotli_or_compress_tar_confirms_by_its_streams_magic() {
    use crate::test_fixtures::compressed_tar_fixture;
    for (name, codec) in [
        ("sample.tar.lz4", TarCodec::Lz4),
        ("sample.tar.br", TarCodec::Brotli),
        ("sample.tar.Z", TarCodec::Lzw),
    ] {
        let bytes = compressed_tar_fixture(name);
        let header = &bytes[..bytes.len().min(ARCHIVE_MAGIC_PREFIX_LEN)];
        assert!(bytes_match_archive_magic(ArchiveFormat::Tar(codec), header), "{name}");
        // The same check as the single file with that compression.
        let [compression] = codec.compressions() else {
            panic!("{name}: one compression");
        };
        let single = ArchiveFormat::Compressed(*compression);
        assert!(bytes_match_archive_magic(single, header), "{name}");
        assert!(
            !bytes_match_archive_magic(ArchiveFormat::Tar(codec), b"#!/bin/sh\necho not a tar\n"),
            "{name}"
        );

        let (_dir, archive) = on_disk(name, bytes);
        let (found, inner) = confirm_archive_boundary_at(&at(&archive, "docs/readme.txt")).expect(name);
        assert_eq!(found, archive, "{name}");
        assert_eq!(inner, relative("docs/readme.txt"), "{name}");
    }
    // An LZ4 frame isn't a `compress` stream, nor the other way round.
    let lz4 = compressed_tar_fixture("sample.tar.lz4");
    assert!(!bytes_match_archive_magic(ArchiveFormat::Tar(TarCodec::Lzw), lz4));
    let lzw = compressed_tar_fixture("sample.tar.Z");
    assert!(!bytes_match_archive_magic(ArchiveFormat::Tar(TarCodec::Lz4), lzw));
}

#[test]
fn a_taz_confirms_as_gzip_or_compress_and_nothing_else() {
    use crate::test_fixtures::compressed_tar_fixture;
    let taz = ArchiveFormat::Tar(TarCodec::GzipOrLzw);
    for (name, fixture) in [("gzip.taz", "sample.taz"), ("compress.taz", "sample.tar.Z")] {
        let bytes = compressed_tar_fixture(fixture);
        assert!(bytes_match_archive_magic(taz, bytes), "{name}");
        let (_dir, archive) = on_disk(name, bytes);
        let (found, inner) = confirm_archive_boundary_at(&at(&archive, "top.txt")).expect(name);
        assert_eq!(found, archive, "{name}");
        assert_eq!(inner, relative("top.txt"), "{name}");
    }
    assert!(!bytes_match_archive_magic(
        taz,
        compressed_tar_fixture("sample.tar.lz4")
    ));
    assert!(!bytes_match_archive_magic(taz, b"BZh91AY&SY"));
}

#[test]
fn confirm_rejects_a_mislabeled_tar_gz() {
    // A `.tar.gz` name whose bytes aren't gzip must not route.
    let (_dir, fake) = on_disk("notreally.tar.gz", b"plain text, definitely not gzip");
    assert!(confirm_archive_boundary_at(&at(&fake, "inner")).is_none());
}

// The split itself (no I/O) is `cmdr_fs::archive_format`'s, tested there.

/// The `std::path` forms the host still calls, on the same fixtures.
#[cfg(unix)]
#[test]
fn the_std_path_forms_answer_as_the_typed_ones() {
    let (dir, _zip) = on_disk("real.zip", b"PK\x03\x04rest-of-archive");
    let zip = dir.native().join("real.zip");
    let (got_zip, got_inner) = confirm_archive_boundary(&zip.join("inner/a.txt")).expect("confirmed boundary");
    assert_eq!(got_zip, zip);
    assert_eq!(got_inner, PathBuf::from("inner/a.txt"));
    assert!(path_is_inside_archive(&zip.join("inner/a.txt")));
    assert!(!path_is_inside_archive(&zip));
    assert!(path_crosses_archive_boundary(&zip));
    assert!(path_targets_archive_file(&zip.join("inner")));
    assert!(!path_targets_archive_file(&dir.native().join("ghost.zip")));
}

/// A stand-in for the first-bytes read that a test can watch: whether the sniff
/// called it, and what it answered.
fn read_answering(
    answer: std::io::Result<Vec<u8>>,
) -> (
    impl FnOnce() -> std::io::Result<Vec<u8>>,
    std::rc::Rc<std::cell::Cell<bool>>,
) {
    let called = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = std::rc::Rc::clone(&called);
    (
        move || {
            seen.set(true);
            answer
        },
        called,
    )
}

/// getcmdr/cmdr#1934: a cloud-only zip goes by its name, unread. Reading its first
/// bytes would make the provider download the whole file to check four of them;
/// the archive's load, which the person asked for, downloads it instead.
#[test]
fn a_cloud_only_archive_is_confirmed_by_its_name_without_reading_it() {
    let (read, called) = read_answering(Ok(b"not a zip".to_vec()));

    assert!(sniff_verdict(
        ArchiveFormat::Zip,
        true,
        read,
        Path::new("/cloud/photos.zip")
    ));
    assert!(!called.get(), "a cloud-only file must not be read to sniff it");
}

/// getcmdr/cmdr#1934: a OneDrive file's first read failed fast, the sniff said "not
/// an archive", and the parent volume listed the zip as a folder (`ENOTDIR`), shown
/// as a damaged archive. A failed read now leaves the name in charge, so the load
/// reports the real fault.
#[test]
fn a_read_that_fails_leaves_the_name_in_charge() {
    use std::io::ErrorKind;
    for kind in [
        ErrorKind::Other,
        ErrorKind::TimedOut,
        ErrorKind::WouldBlock,
        ErrorKind::PermissionDenied,
    ] {
        let (read, called) = read_answering(Err(std::io::Error::from(kind)));

        assert!(
            sniff_verdict(ArchiveFormat::Zip, false, read, Path::new("/cloud/photos.zip")),
            "{kind:?}"
        );
        assert!(called.get());
    }
}

/// Bytes that were read still decide: a mislabeled file, and an empty one, aren't
/// routed, so a text file named `.zip` keeps its "this archive can't be opened".
#[test]
fn bytes_that_were_read_decide() {
    for (bytes, expected) in [
        (b"PK\x03\x04rest".to_vec(), true),
        (b"just some text".to_vec(), false),
        (Vec::new(), false),
    ] {
        let (read, _called) = read_answering(Ok(bytes.clone()));
        assert_eq!(
            sniff_verdict(ArchiveFormat::Zip, false, read, Path::new("/disk/a.zip")),
            expected,
            "{bytes:?}"
        );
    }
}

/// On a real, local, ordinary file the whole confirm still reads and rules by magic.
#[test]
fn an_ordinary_local_file_is_still_sniffed() {
    let (_dir, fake) = on_disk("notes.zip", b"just some text");
    assert!(confirm_archive_boundary_at(&fake).is_none());
    let (_dir, real) = on_disk("real.zip", b"PK\x03\x04rest");
    assert!(confirm_archive_boundary_at(&real).is_some());
}

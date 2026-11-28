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
        let single = ArchiveFormat::Compressed(codec.compression().expect("compressed"));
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

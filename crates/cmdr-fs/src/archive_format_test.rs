use super::*;

#[test]
fn a_7z_names_in_utf16_and_a_zip_or_tar_in_bytes() {
    use crate::app_path::Namer;
    assert_eq!(ArchiveFormat::SevenZ.namer(), Namer::Units);
    for format in [
        ArchiveFormat::Zip,
        ArchiveFormat::Ooxml,
        ArchiveFormat::Tar(TarCodec::Gzip),
    ] {
        assert_eq!(format.namer(), Namer::Bytes, "{format:?}");
    }
}

#[test]
fn the_typed_split_takes_the_first_archive_name_and_keeps_a_remote_root_spelled_exactly() {
    let split = |text: &str| {
        archive_boundary_candidate_at(AppPath::from_normalized(text).expect("canonical"))
            .map(|(archive, inner)| (archive.into_string(), inner.as_str().to_owned()))
    };
    let pair = |archive: &str, inner: &str| Some((archive.to_owned(), inner.to_owned()));

    assert_eq!(split("/x/a.zip/b/c.txt"), pair("/x/a.zip", "b/c.txt"));
    assert_eq!(split("/x/a.zip"), pair("/x/a.zip", ""));
    // Leftmost wins: a nested archive is a plain inner entry.
    assert_eq!(split("/x/a.zip/b.zip/c"), pair("/x/a.zip", "b.zip/c"));
    assert_eq!(
        split("sftp://test_user_1@testnas.local:22/srv/a.tar.gz/d"),
        pair("sftp://test_user_1@testnas.local:22/srv/a.tar.gz", "d")
    );
    assert_eq!(split("/x/plain/folder"), None);
    assert_eq!(split("/x/photo.jpg/y"), None);
    // An authority named like an archive is the first match, as the `std::path`
    // form reads it, and names no file.
    assert_eq!(split("sftp://box.zip/srv/a.zip/x"), None);
    // A name that isn't valid UTF-8 natively is never an archive.
    assert_eq!(split("/x/caf\u{10FEE9}.zip/y"), None);
}

#[test]
fn every_label_round_trips_through_format_for_name() {
    // `Ooxml` is deliberately absent: it covers 10 suffixes, so no single
    // label can round-trip to it, and it answers `zip` (the container it is).
    // Every format that NAMES itself is here — that's what this pins.
    for format in [
        ArchiveFormat::Zip,
        ArchiveFormat::Tar(TarCodec::Plain),
        ArchiveFormat::Tar(TarCodec::Gzip),
        ArchiveFormat::Tar(TarCodec::Bzip2),
        ArchiveFormat::Tar(TarCodec::Xz),
        ArchiveFormat::Tar(TarCodec::Zstd),
        ArchiveFormat::Tar(TarCodec::Lz4),
        ArchiveFormat::Tar(TarCodec::Brotli),
        ArchiveFormat::Tar(TarCodec::Lzw),
        ArchiveFormat::Tar(TarCodec::GzipOrLzw),
        ArchiveFormat::SevenZ,
        ArchiveFormat::Lha,
        ArchiveFormat::Cab,
        ArchiveFormat::Compressed(Compression::Gzip),
        ArchiveFormat::Compressed(Compression::Bzip2),
        ArchiveFormat::Compressed(Compression::Xz),
        ArchiveFormat::Compressed(Compression::Zstd),
        ArchiveFormat::Compressed(Compression::Lz4),
        ArchiveFormat::Compressed(Compression::Brotli),
        ArchiveFormat::Compressed(Compression::Lzw),
        ArchiveFormat::Rar,
        ArchiveFormat::DiskImage(DiskImageKind::Dmg),
        ArchiveFormat::DiskImage(DiskImageKind::Iso),
        ArchiveFormat::Pkg,
    ] {
        assert_eq!(format_for_name(&format!("a.{}", format.label())), Some(format));
    }
}

#[test]
fn detects_tar_codecs_by_suffix() {
    assert_eq!(format_for_name("a.tar"), Some(ArchiveFormat::Tar(TarCodec::Plain)));
    assert_eq!(format_for_name("a.tar.gz"), Some(ArchiveFormat::Tar(TarCodec::Gzip)));
    assert_eq!(format_for_name("a.TGZ"), Some(ArchiveFormat::Tar(TarCodec::Gzip)));
    assert_eq!(format_for_name("a.tar.xz"), Some(ArchiveFormat::Tar(TarCodec::Xz)));
    assert_eq!(format_for_name("a.txz"), Some(ArchiveFormat::Tar(TarCodec::Xz)));
    assert_eq!(format_for_name("a.tar.bz2"), Some(ArchiveFormat::Tar(TarCodec::Bzip2)));
    assert_eq!(format_for_name("a.tbz2"), Some(ArchiveFormat::Tar(TarCodec::Bzip2)));
    assert_eq!(format_for_name("a.tar.zst"), Some(ArchiveFormat::Tar(TarCodec::Zstd)));
    assert_eq!(format_for_name("a.tzst"), Some(ArchiveFormat::Tar(TarCodec::Zstd)));
    assert_eq!(format_for_name("a.zip"), Some(ArchiveFormat::Zip));
    assert_eq!(format_for_name("a.7z"), Some(ArchiveFormat::SevenZ));
}

#[test]
fn lz4_brotli_and_compress_tars_route_to_tar_with_their_aliases() {
    for (name, codec) in [
        ("a.tar.lz4", TarCodec::Lz4),
        ("a.tlz4", TarCodec::Lz4),
        ("a.tar.br", TarCodec::Brotli),
        ("a.tbr", TarCodec::Brotli),
        ("a.tar.Z", TarCodec::Lzw),
        ("a.tZ", TarCodec::Lzw),
        ("A.TAR.LZ4", TarCodec::Lz4),
    ] {
        assert_eq!(format_for_name(name), Some(ArchiveFormat::Tar(codec)), "{name}");
        assert!(ArchiveFormat::Tar(codec).is_sequential(), "{name}");
    }
    // `.taz` is gzip to libarchive but `compress` to 7-Zip, so it routes to a
    // tar whose stream's magic picks between the two.
    assert_eq!(format_for_name("a.TAZ"), Some(ArchiveFormat::Tar(TarCodec::GzipOrLzw)));
    assert_eq!(
        TarCodec::GzipOrLzw.compressions(),
        [Compression::Gzip, Compression::Lzw]
    );
    assert!(ArchiveFormat::Tar(TarCodec::GzipOrLzw).is_sequential());
    assert_eq!(decompressed_name("a.taz"), None);
    // The bare suffixes stay single compressed files.
    assert_eq!(
        format_for_name("a.lz4"),
        Some(ArchiveFormat::Compressed(Compression::Lz4))
    );
    assert_eq!(
        format_for_name("a.br"),
        Some(ArchiveFormat::Compressed(Compression::Brotli))
    );
    assert_eq!(
        format_for_name("a.Z"),
        Some(ArchiveFormat::Compressed(Compression::Lzw))
    );
    assert_eq!(decompressed_name("a.tar.lz4"), None);
}

#[test]
fn lzh_and_lha_are_one_random_access_format() {
    for name in ["old.lzh", "old.lha", "OLD.LZH", "Game.Lha"] {
        assert_eq!(format_for_name(name), Some(ArchiveFormat::Lha), "{name}");
    }
    assert_eq!(format_for_name(".lzh"), None);
    assert!(!ArchiveFormat::Lha.is_sequential());
    assert_eq!(ArchiveFormat::Lha.namer(), crate::app_path::Namer::Bytes);
    assert_eq!(decompressed_name("old.lzh"), None);
}

#[test]
fn a_cab_is_one_sequential_format() {
    for name in ["setup.cab", "DRIVER.CAB", "Data1.Cab"] {
        assert_eq!(format_for_name(name), Some(ArchiveFormat::Cab), "{name}");
    }
    assert_eq!(format_for_name(".cab"), None);
    assert!(ArchiveFormat::Cab.is_sequential());
    assert_eq!(ArchiveFormat::Cab.namer(), crate::app_path::Namer::Bytes);
    assert_eq!(decompressed_name("setup.cab"), None);
}

#[test]
fn tar_gz_wins_over_bare_tar_or_gz() {
    // The `.tar.gz` suffix is gzip-compressed, not the plain `.tar` its
    // substring suggests, nor a single compressed file named `backup.tar`.
    assert_eq!(
        format_for_name("backup.tar.gz"),
        Some(ArchiveFormat::Tar(TarCodec::Gzip))
    );
    assert_eq!(format_for_name("backup.tgz"), Some(ArchiveFormat::Tar(TarCodec::Gzip)));
    assert_eq!(
        format_for_name("backup.tar.zst"),
        Some(ArchiveFormat::Tar(TarCodec::Zstd))
    );
}

#[test]
fn a_bare_compressed_file_is_a_one_file_folder() {
    for (name, codec) in [
        ("notes.txt.gz", Compression::Gzip),
        ("notes.txt.bz2", Compression::Bzip2),
        ("notes.txt.xz", Compression::Xz),
        ("notes.txt.zst", Compression::Zstd),
        ("notes.txt.lz4", Compression::Lz4),
        ("notes.txt.br", Compression::Brotli),
        ("notes.txt.Z", Compression::Lzw),
        ("NOTES.TXT.GZ", Compression::Gzip),
    ] {
        assert_eq!(format_for_name(name), Some(ArchiveFormat::Compressed(codec)), "{name}");
        assert!(has_supported_archive_extension(name), "{name}");
    }
    // A suffix with no stem is a dotfile, as for every other format.
    assert_eq!(format_for_name(".gz"), None);
    let compressed = ArchiveFormat::Compressed(Compression::Gzip);
    assert!(compressed.is_sequential());
    assert_eq!(compressed.namer(), crate::app_path::Namer::Bytes);
}

#[test]
fn the_decompressed_name_drops_the_matched_suffix_only() {
    assert_eq!(decompressed_name("notes.txt.gz"), Some("notes.txt"));
    assert_eq!(decompressed_name("NOTES.TXT.GZ"), Some("NOTES.TXT"));
    assert_eq!(decompressed_name("archive.Z"), Some("archive"));
    assert_eq!(decompressed_name("dump.sql.zst"), Some("dump.sql"));
    // Not a single compressed file: a tar, a zip, a plain file.
    assert_eq!(decompressed_name("backup.tar.gz"), None);
    assert_eq!(decompressed_name("a.zip"), None);
    assert_eq!(decompressed_name("notes.txt"), None);
}

#[test]
fn extension_check_is_case_insensitive_and_needs_a_real_stem() {
    assert!(has_supported_archive_extension("foo.zip"));
    assert!(has_supported_archive_extension("foo.ZIP"));
    assert!(has_supported_archive_extension("archive.name.zip"));
    // Not archives:
    assert!(!has_supported_archive_extension("foo.txt"));
    // A name that IS the word "zip" with no dot is not an archive.
    assert!(!has_supported_archive_extension("zip"));
    // A dotfile with no stem (`.zip`) has no extension.
    assert!(!has_supported_archive_extension(".zip"));
    // The archive extension must be the LAST one.
    assert!(!has_supported_archive_extension("foo.zip.txt"));
}

#[test]
fn non_archives_and_dotfiles_are_none() {
    assert_eq!(format_for_name("notes.txt"), None);
    assert_eq!(format_for_name("tar"), None);
    // A dotfile with no stem is not an archive.
    assert_eq!(format_for_name(".tar"), None);
    assert_eq!(format_for_name(".zip"), None);
    assert_eq!(format_for_name(".7z"), None);
}

#[test]
fn ooxml_documents_and_app_packages_are_browsable_containers() {
    for name in [
        "report.docx",
        "sheet.xlsx",
        "deck.pptx",
        "lib.jar",
        "app.apk",
        "book.epub",
        "app.ipa",
        "addon.xpi",
        "ext.vsix",
        "pkg-1.0-py3-none-any.whl",
    ] {
        assert_eq!(format_for_name(name), Some(ArchiveFormat::Ooxml), "{name}");
        assert!(has_supported_archive_extension(name), "{name} should be browsable");
    }
    // Case-insensitive, and the "needs a real stem" rule still applies.
    assert_eq!(format_for_name("REPORT.DOCX"), Some(ArchiveFormat::Ooxml));
    assert_eq!(format_for_name(".docx"), None);
    assert_eq!(format_for_name("docx"), None);
    // A document is a zip container, so it reads like one and says so.
    assert!(!ArchiveFormat::Ooxml.is_sequential());
    assert_eq!(ArchiveFormat::Ooxml.label(), "zip");
}

#[test]
fn a_document_container_is_a_distinct_format_from_a_plain_zip() {
    // Both are writable (#1736), but an edit treats a document differently (no
    // `__MACOSX` sidecar goes in) and Compress never creates one, so the host
    // still tells `.docx` from `.zip` by its format.
    assert_ne!(format_for_name("report.docx"), format_for_name("archive.zip"));
    assert_eq!(format_for_name("archive.zip"), Some(ArchiveFormat::Zip));
}

#[test]
fn sequential_class_is_correct_per_format() {
    assert!(!ArchiveFormat::Zip.is_sequential());
    assert!(!ArchiveFormat::Tar(TarCodec::Plain).is_sequential());
    assert!(ArchiveFormat::Tar(TarCodec::Gzip).is_sequential());
    assert!(ArchiveFormat::SevenZ.is_sequential());
    assert!(ArchiveFormat::Rar.is_sequential());
}

#[test]
fn rar_and_the_comic_suffixes_route_to_their_container_format() {
    assert_eq!(format_for_name("a.rar"), Some(ArchiveFormat::Rar));
    assert_eq!(format_for_name("A.RAR"), Some(ArchiveFormat::Rar));
    assert_eq!(format_for_name("issue_1.cbr"), Some(ArchiveFormat::Rar));
    assert_eq!(format_for_name("issue_1.cb7"), Some(ArchiveFormat::SevenZ));
    assert_eq!(
        format_for_name("issue_1.cbt"),
        Some(ArchiveFormat::Tar(TarCodec::Plain))
    );
    assert_eq!(format_for_name("issue_1.cbz"), Some(ArchiveFormat::Zip));
    assert_eq!(ArchiveFormat::Rar.namer(), crate::app_path::Namer::Bytes);
    assert_eq!(format_for_name(".rar"), None);
}

/// The case list `archive-paths.test.ts` reads too, so the Rust rule and its
/// TypeScript mirror can't drift (the FE parity test reads only the suffix
/// table, which can't see a rule written as code).
#[test]
fn a_disk_image_routes_by_its_suffix_and_never_by_a_format_cmdr_cant_read() {
    assert_eq!(
        format_for_name("Cmdr.dmg"),
        Some(ArchiveFormat::DiskImage(DiskImageKind::Dmg))
    );
    assert_eq!(
        format_for_name("CMDR.DMG"),
        Some(ArchiveFormat::DiskImage(DiskImageKind::Dmg))
    );
    assert_eq!(
        format_for_name("Installer.ISO"),
        Some(ArchiveFormat::DiskImage(DiskImageKind::Iso))
    );
    for name in ["a.sparseimage", "a.sparsebundle", "a.asif", ".dmg"] {
        assert_eq!(format_for_name(name), None, "{name}");
    }
}

#[test]
fn an_installer_package_routes_by_its_suffix() {
    assert_eq!(format_for_name("Cmdr.PKG"), Some(ArchiveFormat::Pkg));
    assert_eq!(format_for_name(".pkg"), None);
    assert!(ArchiveFormat::Pkg.is_sequential());
    assert_eq!(ArchiveFormat::Pkg.namer(), crate::app_path::Namer::Bytes);
}

#[test]
fn rar_continuation_parts_follow_the_shared_case_list() {
    let cases = include_str!("archive_continuation_cases.txt");
    let mut checked = 0;
    for line in cases.lines().filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let mut columns = line.split('\t');
        let verdict = columns.next().expect("`<verdict>\\t<name>`");
        let name = columns.next().expect("`<verdict>\\t<name>`");
        let first_part = columns.next();
        let (browsable, continuation) = match verdict {
            "browsable" => (true, false),
            "continuation" => (false, true),
            "plain" => (false, false),
            other => panic!("unknown verdict {other:?} in line {line:?}"),
        };
        assert_eq!(has_supported_archive_extension(name), browsable, "{name}");
        assert_eq!(is_archive_continuation_name(name), continuation, "{name}");
        // Every continuation names its set's first part, which is itself browsable.
        assert_eq!(
            continuation,
            first_part.is_some(),
            "only a continuation has a first part: {line:?}"
        );
        assert_eq!(archive_set_first_part_name(name).as_deref(), first_part, "{name}");
        if let Some(first_part) = first_part {
            assert!(has_supported_archive_extension(first_part), "{first_part}");
            assert!(!is_archive_continuation_name(first_part), "{first_part}");
        }
        checked += 1;
    }
    assert!(checked > 10, "the case list parsed to too few cases: {checked}");
}

#[test]
fn candidate_splits_at_the_archive_component() {
    let (zip, inner) = archive_boundary_candidate(Path::new("/a/foo.zip/inner/b.txt")).expect("boundary");
    assert_eq!(zip, PathBuf::from("/a/foo.zip"));
    assert_eq!(inner, PathBuf::from("inner/b.txt"));
}

#[test]
fn candidate_matches_a_trailing_archive_with_empty_inner() {
    let (zip, inner) = archive_boundary_candidate(Path::new("/a/foo.zip")).expect("boundary");
    assert_eq!(zip, PathBuf::from("/a/foo.zip"));
    assert_eq!(inner, PathBuf::from(""));
}

#[test]
fn candidate_keeps_a_remote_volume_prefix_spelled_with_two_slashes() {
    // A remote volume spells its paths `<scheme>://<authority>/…`, which is
    // RELATIVE in `Path`'s terms, so a components rebuild collapses the `//`
    // into `sftp:/…`. That spelling is no longer a path the frontend can do
    // parent arithmetic on, which is how Backspace inside a remote archive
    // went dead and `..` landed on the volume root (ERR-J2U6A).
    //
    // Asserted on the STRING, never on `PathBuf` equality: `Path`'s `Eq` is a
    // component compare, so `sftp:/a` and `sftp://a` compare equal and a
    // `assert_eq!(zip, PathBuf::from(…))` passes on the collapsed spelling.
    let (zip, inner) = archive_boundary_candidate(Path::new(
        "sftp://test_user_1@testnas.local:22/srv/data/foo.zip/inner/b.txt",
    ))
    .expect("boundary");
    assert_eq!(
        zip.to_str().expect("utf-8"),
        "sftp://test_user_1@testnas.local:22/srv/data/foo.zip"
    );
    assert_eq!(inner, PathBuf::from("inner/b.txt"));
}

#[test]
fn candidate_is_none_without_an_archive_component() {
    assert!(archive_boundary_candidate(Path::new("/a/b/c.txt")).is_none());
    assert!(archive_boundary_candidate(Path::new("/a/b/c")).is_none());
}

#[test]
fn candidate_is_case_insensitive_mid_path() {
    let (zip, inner) = archive_boundary_candidate(Path::new("/a/FOO.ZIP/x")).expect("boundary");
    assert_eq!(zip, PathBuf::from("/a/FOO.ZIP"));
    assert_eq!(inner, PathBuf::from("x"));
}

#[test]
fn candidate_leftmost_wins_so_nested_archives_are_not_recursed() {
    // The inner `b.zip` is a plain entry inside `a.zip`, not a second
    // boundary: the leftmost archive component wins.
    let (zip, inner) = archive_boundary_candidate(Path::new("/a.zip/b.zip/x")).expect("boundary");
    assert_eq!(zip, PathBuf::from("/a.zip"));
    assert_eq!(inner, PathBuf::from("b.zip/x"));
}

#[test]
fn candidates_list_every_archive_component_left_to_right_sliced() {
    let found: Vec<(String, String)> =
        archive_boundary_candidates(Path::new("sftp://nas/backups.zip/r/Browse snapshots/latest/b.zip/x/"))
            .map(|(zip, inner)| (zip.to_string_lossy().into_owned(), inner.to_string_lossy().into_owned()))
            .collect();
    assert_eq!(
        found,
        [
            (
                "sftp://nas/backups.zip".to_string(),
                "r/Browse snapshots/latest/b.zip/x/".to_string()
            ),
            (
                "sftp://nas/backups.zip/r/Browse snapshots/latest/b.zip".to_string(),
                "x/".to_string()
            ),
        ]
    );
    assert_eq!(archive_boundary_candidates(Path::new("")).count(), 0);
    assert_eq!(archive_boundary_candidates(Path::new("/a/b.txt")).count(), 0);
}

#[test]
fn candidate_splits_a_double_extension_at_the_whole_component() {
    // `.tar.gz` is one path component, so the split includes the full name —
    // never `foo.tar` with `.gz` as inner.
    let (zip, inner) = archive_boundary_candidate(Path::new("/a/foo.tar.gz/inner/b.txt")).expect("boundary");
    assert_eq!(zip, PathBuf::from("/a/foo.tar.gz"));
    assert_eq!(inner, PathBuf::from("inner/b.txt"));
}

#[test]
fn an_exe_is_a_sniff_confirmed_candidate_and_never_a_plain_archive_name() {
    for name in ["setup.exe", "SETUP.EXE", "My Installer.Exe"] {
        assert_eq!(sniffed_format_for_name(name), Some(ArchiveFormat::Rar), "{name}");
        // The row flag and every pure split believe only the direct tier.
        assert_eq!(format_for_name(name), None, "{name}");
        assert!(!has_supported_archive_extension(name), "{name}");
    }
    assert_eq!(sniffed_format_for_name(".exe"), None, "a dotfile has no stem");
    assert_eq!(sniffed_format_for_name("setup.zip"), None);
    assert_eq!(sniffed_format_for_name("notes.txt"), None);
}

#[test]
fn only_the_sfx_split_stops_at_an_exe() {
    let text = "/x/setup.exe/docs/readme.txt";
    let path = AppPath::from_normalized(text).expect("canonical");
    assert!(archive_boundary_candidate_at(path).is_none());
    assert!(archive_boundary_candidate(Path::new(text)).is_none());
    let (archive, inner) = sfx_boundary_candidate_at(path).expect("an exe candidate");
    assert_eq!(
        (archive.into_string(), inner.as_str().to_owned()),
        ("/x/setup.exe".to_owned(), "docs/readme.txt".to_owned())
    );
    // Leftmost of either tier wins.
    let nested = AppPath::from_normalized("/x/a.zip/setup.exe/y").expect("canonical");
    assert_eq!(
        sfx_boundary_candidate_at(nested).expect("split").0.into_string(),
        "/x/a.zip"
    );
    assert!(sfx_boundary_candidate_at(AppPath::from_normalized("/x/notes.txt").expect("canonical")).is_none());
}

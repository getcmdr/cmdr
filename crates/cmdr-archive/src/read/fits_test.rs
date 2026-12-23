//! The line `check_names` draws is the reader's.

use std::sync::Arc;

use super::*;
use crate::read::source::BytesSource;
use crate::test_fixtures::{build_zip, dir, stored};

/// The smallest limits `accepts` still takes, found from below.
fn smallest_limits(accepts: impl Fn(TreeLimits) -> bool) -> (usize, usize) {
    let fits = |nodes, path_bytes| accepts(TreeLimits { nodes, path_bytes });
    let nodes = (0..).find(|nodes| fits(*nodes, usize::MAX)).expect("some limit fits");
    let path_bytes = (0..).find(|bytes| fits(usize::MAX, *bytes)).expect("some limit fits");
    (nodes, path_bytes)
}

/// Compress asks `check_names` before it packs, so it must turn an archive down at exactly
/// the limit the reader would: one lower and it refuses an archive Cmdr could open, one
/// higher and the refusal comes after hours of packing. Held to real archives, read by the
/// real parsers, with what makes a naive count wrong: folders only the paths imply, a
/// folder's trailing slash, a name Windows separators split, and a hidden
/// `__MACOSX` entry.
#[test]
fn check_names_draws_the_line_where_reading_the_archive_does() {
    let names = [
        ("photos/", true),
        ("photos/2026/may/beach.jpg", false),
        ("photos/2026/may/dunes.jpg", false),
        ("a\\b.txt", false),
        ("__MACOSX/photos/._2026", false),
        ("empty/", true),
        // Back in a folder it left, and through empty and `.` parts that name nothing.
        ("photos/2026/may/dawn.jpg", false),
        ("photos//2026/./june.jpg", false),
        // One the reader hides.
        ("photos/../../escape.txt", false),
    ];

    let zip = build_zip(
        &names
            .iter()
            .map(|(name, is_dir)| if *is_dir { dir(*name) } else { stored(*name, b"x") })
            .collect::<Vec<_>>(),
    );
    let zip_reads = |limits| {
        let entries = super::super::zip::parse(&BytesSource::new(zip.clone())).expect("the zip parses");
        build_index_within(entries, SidecarLayout::MacosxFolder, limits).is_ok()
    };
    let zip_checks = |limits| check_names_within(names, ArchiveFormat::Zip, limits).is_ok();
    // Root, photos, 2026, may, four photos, a, b.txt, and empty; the sidecar and the hidden
    // entry are no items.
    assert_eq!(smallest_limits(zip_reads).0, 11);
    assert_eq!(smallest_limits(zip_checks), smallest_limits(zip_reads), "a zip");

    // The same zip, its sidecar known only by how long its name is, as a compress knows it.
    let (sidecars, items): (Vec<_>, Vec<_>) = names.iter().partition(|(name, _)| name.starts_with("__MACOSX"));
    let sidecar_bytes: usize = sidecars.iter().map(|(name, _)| name.len()).sum();
    let counts_sidecars = |limits: TreeLimits| {
        let room = ArchiveIndex::room_for_sidecar_names(items.iter().map(|(name, _)| *name), limits.path_bytes);
        sidecar_bytes <= room && check_names_within(items.iter().copied(), ArchiveFormat::Zip, limits).is_ok()
    };
    assert_eq!(
        smallest_limits(counts_sidecars),
        smallest_limits(zip_reads),
        "a zip's sidecars"
    );

    // A 7z names a folder without its slash, and has no sidecars to hide.
    let names = names.map(|(name, is_dir)| (name.trim_end_matches('/'), is_dir));
    let seven_z = {
        let mut writer = sevenz_rust2::ArchiveWriter::new(std::io::Cursor::new(Vec::new())).expect("7z writer");
        for (name, is_dir) in names {
            let entry = if is_dir {
                sevenz_rust2::ArchiveEntry::new_directory(name)
            } else {
                sevenz_rust2::ArchiveEntry::new_file(name)
            };
            let bytes = (!is_dir).then_some(&b"x"[..]);
            writer.push_archive_entry(entry, bytes).expect("push an entry");
        }
        writer.finish().expect("finish the 7z").into_inner()
    };
    let seven_z_reads = |limits| {
        let source = Arc::new(BytesSource::new(seven_z.clone()));
        let (entries, ()) = super::super::sevenz::parse(source, None).expect("the 7z parses");
        build_index_within(entries, SidecarLayout::None, limits).is_ok()
    };
    let seven_z_checks = |limits| check_names_within(names, ArchiveFormat::SevenZ, limits).is_ok();
    assert_eq!(smallest_limits(seven_z_checks), smallest_limits(seven_z_reads), "a 7z");
}

/// The reader's whole pass takes a third of a second for 100,000 files, and more than a second
/// for 300,000 (a release build, 2026-12-23). So a plan that walks its folders in order, as every
/// compress's does, is let through on a count alone, up to the limits themselves.
#[test]
fn a_plan_in_folder_order_is_counted_to_the_byte_without_the_readers_pass() {
    let names = [
        ("photos/", true),
        ("photos/2026/", true),
        ("photos/2026/beach.jpg", false),
        ("photos/2026/dunes.jpg", false),
        ("photos/notes.txt", false),
    ];
    let check = |limits| check_names_within(names, ArchiveFormat::Zip, limits).is_ok();
    let counted = |limits| surely_fits(names, limits);
    assert_eq!(smallest_limits(counted), smallest_limits(check));
}

/// The entry cap a 7z's parser has of its own bites when entries outnumber the tree's nodes.
#[test]
fn check_names_counts_a_7zs_entries_apart_from_its_tree() {
    let twice = [("a", false), ("a", false), ("a", false), ("a", false)];
    let within = |nodes| {
        let limits = TreeLimits {
            nodes,
            path_bytes: usize::MAX,
        };
        check_names_within(twice, ArchiveFormat::SevenZ, limits)
    };
    assert!(matches!(within(3), Err(ArchiveError::TooManyItems { max: 3 })));
    assert!(within(4).is_ok());
}

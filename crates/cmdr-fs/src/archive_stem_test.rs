use super::{archive_stem, stem_in};
use crate::archive_format::{ArchiveExtensionOverrides, ArchiveExtensions};

#[test]
fn a_suffix_and_a_rar_part_number_go_and_the_case_stays() {
    for (name, stem) in [
        ("photos.zip", "photos"),
        ("photos.tar.gz", "photos"),
        ("Photos 2026.TAR.GZ", "Photos 2026"),
        ("photos.tgz", "photos"),
        ("photos.7z", "photos"),
        ("photos.rar", "photos"),
        ("photos.part1.rar", "photos"),
        ("photos.part01.rar", "photos"),
        ("photos.PART001.RAR", "photos"),
        // A self-extracting set numbers its parts too.
        ("setup.exe", "setup"),
        ("setup.part1.exe", "setup"),
        // Only a RAR set is numbered this way.
        ("photos.part1.zip", "photos.part1"),
        ("photos.part.rar", "photos.part"),
        // A single compressed file keeps the name of the file inside it.
        ("notes.txt.gz", "notes.txt"),
        ("版本.zip", "版本"),
    ] {
        assert_eq!(archive_stem(name), stem, "{name}");
    }
}

/// Whatever the cut leaves has to work as a folder's name: never empty, never
/// dots alone, never one Windows or an SMB server refuses for its ending.
#[test]
fn what_is_left_always_works_as_a_folder_name() {
    for (name, stem) in [
        // No stem in front of the suffix: a dotfile, not an archive.
        (".zip", ".zip"),
        (".part1.rar", ".part1"),
        ("..zip", "..zip"),
        ("...zip", "...zip"),
        (" .zip", " .zip"),
        ("photos .zip", "photos"),
        ("photos..zip", "photos"),
        (".hidden.zip", ".hidden"),
        // No archive name at all stays as it is, its ending included.
        ("notes", "notes"),
        ("notes.txt", "notes.txt"),
        ("odd. ", "odd. "),
        ("", ""),
    ] {
        assert_eq!(archive_stem(name), stem, "{name:?}");
    }
}

/// A suffix the person added in Settings goes like a built-in one, and one they
/// removed makes the name a plain file's.
#[test]
fn the_suffixes_the_person_edited_count() {
    let table = ArchiveExtensions::from_overrides(&ArchiveExtensionOverrides {
        added_archives: vec!["ktmod".to_string()],
        added_documents: Vec::new(),
        removed: vec!["zip".to_string()],
    });
    assert_eq!(stem_in(&table, "Garage.KTMOD"), "Garage");
    assert_eq!(stem_in(&table, "photos.zip"), "photos.zip");
    assert_eq!(stem_in(&table, "photos.rar"), "photos");
}

//! Which left-out files [`ArchiveIndex::unlisted_files`] counts: every one whose contents no copy
//! brings along, and nothing else.

use std::sync::Arc;

use super::name::{MAX_COMPONENT_DEPTH, MAX_ENTRY_PATH_BYTES};
use super::source::BytesSource;
use super::tar_fixtures::{CODECS, FOLDER, Member, SYMLINK, file, member, parse, tar_of};
use super::{ArchiveFormat, ArchiveIndex};
use crate::test_fixtures::{build_solid_7z, build_zip, dir, stored};

fn too_deep() -> String {
    vec!["d"; MAX_COMPONENT_DEPTH + 1].join("/")
}

fn zip_index(entries: &[crate::test_fixtures::FixtureFile]) -> ArchiveIndex {
    let source = Arc::new(BytesSource::new(build_zip(entries)));
    ArchiveIndex::parse(source, ArchiveFormat::Zip, None).expect("the zip parses")
}

/// How many files a tar of `members` leaves out, the same for a plain one and a compressed one.
fn unlisted_in_tar(members: &[Member]) -> usize {
    let tar = tar_of(members);
    let [plain, gzip] = CODECS.map(|codec| parse(codec, &tar).expect("the tar parses").unlisted_files());
    assert_eq!(plain, gzip);
    plain
}

#[test]
fn a_zip_counts_a_file_left_out_for_each_reason() {
    for left_out in [
        "../up.txt",
        "a/../up.txt",
        "a\\..\\up.txt",
        ".",
        "",
        &too_deep(),
        "shown.txt/below.txt",
    ] {
        let index = zip_index(&[stored("shown.txt", "s"), stored(left_out, "left out")]);
        assert_eq!(index.unlisted_files(), 1, "{left_out:?}");
        assert!(index.exists("shown.txt"), "{left_out:?}");
    }
}

#[test]
fn a_tar_counts_a_file_left_out_for_each_reason() {
    let deep = too_deep();
    let long = "n".repeat(MAX_ENTRY_PATH_BYTES + 1);
    for left_out in ["../up.txt", ".", &deep, &long, "shown.txt/below.txt"] {
        // The long ones don't fit a tar header, so a pax record names each.
        let left_out_file = file("named-by-pax", "left out").records(&[("path", left_out.as_bytes())]);
        let label = &left_out[..left_out.len().min(40)];
        assert_eq!(
            unlisted_in_tar(&[file("shown.txt", "s"), left_out_file]),
            1,
            "{label:?}"
        );
    }
}

#[test]
fn a_7z_counts_too() {
    let source = Arc::new(BytesSource::new(build_solid_7z(&[
        ("shown.txt", b"s"),
        ("../up.txt", b"left out"),
    ])));
    let index = ArchiveIndex::parse(source, ArchiveFormat::SevenZ, None).expect("the 7z parses");
    assert_eq!(index.unlisted_files(), 1);
}

#[test]
fn an_ordinary_archive_leaves_nothing_out() {
    let index = zip_index(&[dir("a/"), stored("a/b.txt", "b"), stored("/absolute.txt", "c")]);
    assert_eq!(index.unlisted_files(), 0);
}

/// `tar -C folder -c .` opens with a `./` folder entry, whose name is empty once normalized. That's
/// every other tar on a server, and it's missing nothing.
#[test]
fn a_folder_with_a_refused_name_is_no_missing_file() {
    let members = [
        member(FOLDER, "./", "", ""),
        file("./a.txt", "a"),
        member(FOLDER, "../up/", "", ""),
        member(FOLDER, "a.txt/below/", "", ""),
    ];
    assert_eq!(unlisted_in_tar(&members), 0);
}

/// Appending a newer version of a file is how a tar is updated.
#[test]
fn an_older_version_under_the_same_name_doesnt_count() {
    assert_eq!(unlisted_in_tar(&[file("a.txt", "old"), file("a.txt", "new")]), 0);
    assert_eq!(
        unlisted_in_tar(&[
            file("a.txt", "shown"),
            file("../up.txt", "old"),
            file("../up.txt", "new"),
            file("a.txt/below.txt", "old"),
            file("a.txt/below.txt", "new"),
        ]),
        2,
        "a left-out file counts once, however many versions it has"
    );
}

/// Whichever of the two comes first in the archive, the other one can't be reached.
#[test]
fn a_file_at_a_folders_path_counts_and_so_does_one_below_a_link() {
    assert_eq!(unlisted_in_tar(&[file("a/b.txt", "b"), file("a", "the file")]), 1);
    assert_eq!(
        unlisted_in_tar(&[member(SYMLINK, "a", "elsewhere", ""), file("a/b.txt", "b")]),
        1
    );
}

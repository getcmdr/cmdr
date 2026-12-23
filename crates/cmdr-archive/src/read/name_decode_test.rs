//! Two files whose names decode alike each keep a path of their own. What the
//! decoding itself picks is pinned end to end, in `tar_names_test.rs`,
//! `tar_encodings_test.rs`, and `cab_test.rs`.

use super::*;
use crate::read::raw::MAX_TREE_NODES;

/// An archive's entries, in order: a trailing `/` makes a folder, and a name that
/// isn't UTF-8 is still to be decoded.
fn decoded(names: &[&[u8]]) -> Result<Vec<String>, ArchiveError> {
    let mut undecoded = Vec::new();
    let mut entries: Vec<(RawEntry, ())> = Vec::new();
    for bytes in names {
        let name = String::from_utf8(bytes.to_vec()).unwrap_or_else(|err| {
            undecoded.push(UndecodedName {
                entry: entries.len(),
                bytes: err.into_bytes(),
            });
            String::new()
        });
        entries.push((
            RawEntry {
                name,
                is_dir: bytes.ends_with(b"/"),
                is_symlink: false,
                size: Some(0),
                compressed_size: 0,
                modified: None,
                encrypted: false,
                mode: None,
                xattrs: Vec::new(),
                sidecar_xattrs: None,
            },
            (),
        ));
    }
    decode_names(&mut entries, &undecoded)?;
    Ok(entries.into_iter().map(|(entry, ())| entry.name).collect())
}

fn names(names: &[&[u8]]) -> Vec<String> {
    decoded(names).expect("a few names")
}

#[test]
fn a_decoded_name_yields_to_one_that_was_text_whichever_comes_first() {
    let utf8 = "caf\u{e9}.txt".as_bytes();
    assert_eq!(names(&[utf8, b"caf\xE9.txt"]), ["café.txt", "café (1).txt"]);
    assert_eq!(names(&[b"caf\xE9.txt", utf8]), ["café (1).txt", "café.txt"]);
}

#[test]
fn a_number_already_taken_is_skipped() {
    assert_eq!(
        names(&[
            b"\xE9.txt",
            "\u{e9}.txt".as_bytes(),
            "\u{e9} (1).txt".as_bytes(),
            b"\xE9 (1).txt"
        ]),
        ["é (2).txt", "é.txt", "é (1).txt", "é (3).txt"]
    );
}

/// `€` is `80` and `A2 E3` in GBK. The names beside it settle the encoding.
#[test]
fn two_spellings_of_one_character_stay_two_files() {
    let (gbk, _, _) = encoding_rs::GBK.encode("我的照片文档音乐.txt");
    assert_eq!(
        names(&[&gbk, b"\x80.txt", b"\xA2\xE3.txt"]),
        ["我的照片文档音乐.txt", "€.txt", "€ (1).txt"]
    );
}

/// A tar holds a file twice when it was added to later: the same bytes are the
/// same file, and the tree keeps the later one.
#[test]
fn the_same_bytes_twice_are_one_file() {
    assert_eq!(names(&[b"\xE9.txt", b"./\xE9.txt"]), ["é.txt", "./é.txt"]);
    assert_eq!(
        names(&["\u{e9}.txt".as_bytes(), b"\xE9.txt", b"\xE9.txt"]),
        ["é.txt", "é (1).txt", "é (1).txt"]
    );
}

#[test]
fn folders_that_decode_alike_are_one_and_the_files_in_them_stay_apart() {
    assert_eq!(
        names(&[
            "\u{e9}/".as_bytes(),
            "\u{e9}/a.txt".as_bytes(),
            b"\xE9/",
            b"\xE9/a.txt",
            b"\xE9/b.txt"
        ]),
        ["é/", "é/a.txt", "é/", "é/a (1).txt", "é/b.txt"]
    );
}

/// The tree gives a path to a folder or to a file, never both, so either would
/// hide the other, or what's in it.
#[test]
fn a_file_yields_to_a_folder_of_its_decoded_name() {
    assert_eq!(names(&["\u{e9}/x".as_bytes(), b"\xE9"]), ["é/x", "é (1)"]);
    assert_eq!(names(&["\u{e9}".as_bytes(), b"\xE9/x"]), ["é (1)", "é/x"]);
}

#[test]
fn a_big_number_and_a_folders_dot_are_no_trap() {
    assert_eq!(
        names(&["d.d/\u{e9} (4294967295)".as_bytes(), b"d.d/\xE9 (4294967295)"]),
        ["d.d/é (4294967295)", "d.d/é (4294967295) (1)"]
    );
}

/// Every folder on the way to a name takes a claim, so a small archive of deep
/// names could ask for more memory than the tree would ever be let have.
#[test]
fn more_paths_than_a_tree_may_hold_are_refused() {
    let deep = "/a".repeat(250);
    let paths: Vec<String> = (0..=MAX_TREE_NODES / 250).map(|n| format!("\u{e9}{n}{deep}")).collect();
    let mut all: Vec<&[u8]> = paths.iter().map(|path| path.as_bytes()).collect();
    all.push(b"\xE9");
    assert!(matches!(decoded(&all), Err(ArchiveError::TooLarge(_))));
}

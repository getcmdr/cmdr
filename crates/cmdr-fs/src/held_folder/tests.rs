//! A folder swapped for a link after it was opened, which is what holding it is for.

use std::io::{ErrorKind, Read};
use std::os::unix::fs::symlink;

use super::*;
use crate::testing::TestDir;

fn text_of(held: &HeldFolder, name: &str) -> String {
    let mut text = String::new();
    held.open_file(name.as_ref())
        .expect("the file")
        .read_to_string(&mut text)
        .expect("its text");
    text
}

#[test]
fn a_folder_swapped_for_a_link_still_reads_as_the_one_that_was_opened() {
    let dir = TestDir::new("held-swap");
    let root = dir.canonicalize().expect("a real path");
    for (folder, text) in [("mine", "mine"), ("theirs", "secret")] {
        std::fs::create_dir(root.join(folder)).expect("a folder");
        std::fs::write(root.join(folder).join("note.txt"), text).expect("a file");
    }
    let held = HeldFolder::open(&root.join("mine")).expect("a folder");
    assert_eq!(held.real(), root.join("mine"));
    std::fs::rename(root.join("mine"), root.join("moved")).expect("moved away");
    symlink(root.join("theirs"), root.join("mine")).expect("a link in its place");
    assert_eq!(text_of(&held, "note.txt"), "mine");
    // Opened now, the path leads elsewhere, and says so.
    let again = HeldFolder::open(&root.join("mine")).expect("a folder");
    assert_eq!(again.real(), root.join("theirs"));
}

#[test]
fn a_link_in_the_folder_is_not_followed_and_only_one_name_opens() {
    let dir = TestDir::new("held-link");
    std::fs::write(dir.join("secret.txt"), "secret").expect("a file");
    std::fs::create_dir(dir.join("mine")).expect("a folder");
    symlink(dir.join("secret.txt"), dir.join("mine/link.txt")).expect("a link");
    symlink(dir.join("nowhere"), dir.join("mine/dead.txt")).expect("a link");
    let held = HeldFolder::open(&dir.join("mine")).expect("a folder");
    let refused = |name: &str| held.open_file(name.as_ref()).expect_err("refused").kind();
    // The same answer whatever a link leads to.
    assert_eq!(refused("link.txt"), ErrorKind::NotFound);
    assert_eq!(refused("dead.txt"), ErrorKind::NotFound);
    assert_eq!(refused("missing.txt"), ErrorKind::NotFound);
    for not_a_name in ["../secret.txt", "..", ".", "", "/etc/hosts", "link.txt/"] {
        assert_eq!(refused(not_a_name), ErrorKind::InvalidInput, "{not_a_name:?}");
    }
    assert!(
        HeldFolder::open(&dir.join("secret.txt")).is_err(),
        "a file is no folder"
    );
}

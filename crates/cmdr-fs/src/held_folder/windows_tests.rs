//! Windows has no open relative to a folder: what holds is that a held folder can't be moved, and that the opened
//! file says where it is.

use std::io::{ErrorKind, Read};

use super::*;
use crate::testing::TestDir;

/// A folder link any account can make, where a symlink takes a privilege.
fn junction(target: &Path, link: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(made, "mklink /J {}", link.display());
}

/// `mine` and `theirs`, each with a `note.txt` that says whose it is.
fn two_folders(dir: &Path) {
    for (folder, text) in [("mine", "mine"), ("theirs", "secret")] {
        std::fs::create_dir(dir.join(folder)).expect("a folder");
        std::fs::write(dir.join(folder).join("note.txt"), text).expect("a file");
    }
}

#[test]
fn a_held_folder_stays_where_it_is_and_reads_as_itself() {
    let dir = TestDir::new("held-stays");
    two_folders(&dir);
    let held = HeldFolder::open(&dir.join("mine")).expect("a folder");
    assert_eq!(held.real(), dir.join("mine").canonicalize().expect("its real path"));
    assert!(std::fs::rename(dir.join("mine"), dir.join("moved")).is_err());
    let mut text = String::new();
    // In any case: NTFS has one name for both.
    let mut file = held.open_file("NOTE.txt".as_ref()).expect("the file");
    file.read_to_string(&mut text).expect("its text");
    assert_eq!(text, "mine");
    drop((held, file));
    std::fs::rename(dir.join("mine"), dir.join("moved")).expect("free again");
}

#[test]
fn a_folder_link_says_where_it_leads_and_isnt_followed_inside_a_held_one() {
    let dir = TestDir::new("held-junction");
    two_folders(&dir);
    junction(&dir.join("theirs"), &dir.join("link"));
    let through = HeldFolder::open(&dir.join("link")).expect("a folder");
    assert_eq!(
        through.real(),
        dir.join("theirs").canonicalize().expect("its real path")
    );
    junction(&dir.join("theirs"), &dir.join("mine").join("link"));
    let held = HeldFolder::open(&dir.join("mine")).expect("a folder");
    let refused = |name: &str| held.open_file(name.as_ref()).expect_err("refused").kind();
    assert_eq!(refused("link"), ErrorKind::NotFound);
    assert_eq!(refused("missing.txt"), ErrorKind::NotFound);
}

/// The handle of a file on a mapped drive names the share, and everyone else calls it by the letter.
#[test]
fn a_mapped_drive_keeps_its_letter() {
    use super::platform::{below_the_letter, rooted};
    let share = rooted(r"\\?\UNC\testnas.local\photos".into());
    assert_eq!(
        Path::new(r"\\?\UNC\testnas.local\photos\x").parent(),
        Some(share.as_path())
    );
    let by_letter = |real: &str| below_the_letter(Path::new(r"Z:\"), &share, &rooted(real.into()));
    assert_eq!(
        by_letter(r"\\?\UNC\testnas.local\photos\2026\may"),
        Some(r"Z:\2026\may".into())
    );
    assert_eq!(by_letter(r"\\?\UNC\testnas.local\photos"), Some(r"Z:\".into()));
    // A link on the way led to another share, or to this computer.
    assert_eq!(by_letter(r"\\?\UNC\testnas.local\photos-2\x"), None);
    assert_eq!(by_letter(r"\\?\C:\x"), None);
}

/// ❗ A link to another file of the same folder is one too: a name can be what keeps a file from being read.
#[test]
fn a_link_to_another_file_of_the_same_folder_isnt_followed() {
    if crate::testing::skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("held-sibling");
    std::fs::write(dir.join("id_rsa"), "secret").expect("a file");
    std::os::windows::fs::symlink_file(dir.join("id_rsa"), dir.join("note.txt")).expect("a link");
    let held = HeldFolder::open(&dir).expect("a folder");
    let refused = held.open_file("note.txt".as_ref()).expect_err("refused");
    assert_eq!(refused.kind(), ErrorKind::NotFound);
    assert!(held.open_file("id_rsa".as_ref()).is_ok());
}

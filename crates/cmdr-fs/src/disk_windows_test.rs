//! Each call reaches the file it names, with the neighbor Win32 would reach beside it.

use std::path::{Path, PathBuf};

use super::openable;
use crate::app_path::AppPathBuf;
use crate::disk;
use crate::testing::TestDir;

/// A path Win32 opens as it's spelled stays the very path given, so nothing changes for it: an
/// ordinary one, one past `MAX_PATH`, a share's, and one that's verbatim already.
#[test]
fn a_path_with_no_such_name_is_the_path_given() {
    let long = format!(r"C:\{}", vec!["a name of twenty chars"; 20].join(r"\"));
    for given in [
        r"C:\Users\x\report.txt",
        "C:/Users/x/report.txt",
        &long,
        r"\\testnas.local\share\x",
        r"\\testnas.local.\share\x",
        r"\\?\C:\x\notes.",
        "relative.txt",
    ] {
        let opened = openable(Path::new(given)).expect("it opens as given");
        assert!(matches!(opened, std::borrow::Cow::Borrowed(_)), "{given}");
        assert_eq!(opened.as_os_str(), given);
    }
}

#[test]
fn a_name_win32_rewrites_opens_verbatim_and_a_relative_one_is_refused() {
    for (given, opened) in [
        (r"C:\x\notes.", r"\\?\C:\x\notes."),
        ("C:/x/notes.", r"\\?\C:\x\notes."),
        (r"C:\x\new.\a.txt", r"\\?\C:\x\new.\a.txt"),
        (r"\\testnas.local\share\a ", r"\\?\UNC\testnas.local\share\a "),
        (r"C:\x\nul", r"\\?\C:\x\nul"),
    ] {
        assert_eq!(
            &*openable(Path::new(given)).expect("it has a verbatim form"),
            Path::new(opened)
        );
    }
    assert!(openable(Path::new("notes.")).is_err(), "❌ never the neighbor");
}

/// Two spellings that look verbatim, and that Win32 rewrites all the same: one naming such a name is
/// refused, ❌ never opened as the neighbor.
#[test]
fn a_device_spelling_isnt_verbatim() {
    for given in ["//?/C:/x/notes.", r"\\.\C:\x\notes."] {
        let rewritten = std::path::absolute(given).expect("GetFullPathNameW answers");
        assert_eq!(rewritten.file_name().unwrap(), "notes", "what Win32 makes of {given}");
        assert!(openable(Path::new(given)).is_err(), "{given}");
    }
}

/// `notes.` beside `notes`, through every call, the neighbor untouched.
#[test]
fn every_call_acts_on_the_file_it_names() {
    let dir = TestDir::new("disk_literal_names");
    let at = |name: &str| -> PathBuf { dir.join(name) };
    let verbatim = |name: &str| AppPathBuf::from_native(&at(name)).unwrap().to_native().unwrap();
    std::fs::write(at("notes"), "the neighbor").unwrap();

    assert!(
        disk::symlink_metadata(at("notes.")).is_err(),
        "only the neighbor is there"
    );
    std::io::Write::write_all(&mut disk::create(at("notes.")).unwrap(), b"odd").unwrap();
    assert_eq!(disk::metadata(at("notes.")).unwrap().len(), 3);
    assert_eq!(
        std::io::read_to_string(disk::open(at("notes.")).unwrap()).unwrap(),
        "odd"
    );
    assert_eq!(disk::canonicalize(at("notes.")).unwrap().file_name().unwrap(), "notes.");

    disk::rename(at("notes."), at("moved ")).unwrap();
    assert!(!disk::exists(at("notes.")));
    assert_eq!(std::fs::read_to_string(verbatim("moved ")).unwrap(), "odd");
    disk::remove_file(at("moved ")).unwrap();

    disk::create_dir(at("sub.")).unwrap();
    assert!(disk::is_dir(at("sub.")) && !disk::exists(at("sub")));
    crate::dir_read::remove_empty_dir(&at("sub.")).unwrap();

    assert_eq!(std::fs::read_to_string(at("notes")).unwrap(), "the neighbor");
}

/// A walk goes into `new.` itself, ❌ never into `new` twice, and a removal takes only the one.
#[test]
fn a_walk_a_size_walk_and_a_removal_keep_a_folder_and_its_neighbor_apart() {
    use crate::dir_read::{remove_dir_all, walk, walk_sizes};
    let dir = TestDir::new("disk_literal_walk");
    for (folder, bytes) in [("new", "1"), ("new.", "4444"), ("new ", "666666")] {
        let folder = AppPathBuf::from_native(&dir.join(folder)).unwrap().to_native().unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("in.txt"), bytes).unwrap();
    }
    let total = |entries: crate::dir_read::Walk| -> u64 {
        entries
            .map(|entry| entry.expect("readable"))
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| entry.metadata().expect("its own size").len())
            .sum()
    };
    assert_eq!(total(walk(&*dir)), 11);
    assert_eq!(total(walk_sizes(&*dir)), 11);
    let sized: u64 = walk_sizes(&*dir)
        .map(|entry| entry.expect("readable"))
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.sized().expect("sized").len())
        .sum();
    assert_eq!(sized, 11, "the size walk counts each folder once");

    remove_dir_all(dir.join("new.")).unwrap();
    assert_eq!(total(walk(&*dir)), 7);
}

fn junction(target: &Path, link: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(made, "mklink /J {}", link.display());
}

/// A link to a folder is a leaf: `remove_file` takes it as the link, broken or not, and under a name
/// Win32 rewrites, as `unlink` does elsewhere.
#[test]
fn removing_a_link_to_a_folder_takes_the_link() {
    let symlinks = !crate::testing::skip_without_symlinks();
    let dir = TestDir::new("disk_folder_links");
    let at = |name: &str| dir.join(name);
    std::fs::create_dir(at("target")).unwrap();
    std::fs::write(at("target").join("keep.txt"), "keep").unwrap();
    std::fs::create_dir(at("gone")).unwrap();
    let mut links = vec!["junction", "broken junction"];
    junction(&at("target"), &at("junction"));
    junction(&at("gone"), &at("broken junction"));
    if symlinks {
        links.extend(["link", "broken link", "link."]);
        std::os::windows::fs::symlink_dir(at("target"), at("link")).unwrap();
        std::os::windows::fs::symlink_dir(at("gone"), at("broken link")).unwrap();
        std::os::windows::fs::symlink_dir(at("target"), &*openable(&at("link.")).unwrap()).unwrap();
    }
    std::fs::remove_dir(at("gone")).unwrap();

    for link in links {
        disk::remove_file(at(link)).unwrap_or_else(|e| panic!("{link}: {e}"));
        assert!(disk::symlink_metadata(at(link)).is_err(), "{link}");
    }
    assert_eq!(std::fs::read_to_string(at("target").join("keep.txt")).unwrap(), "keep");
}

/// ❌ Never a folder itself, an empty one included, and the refusal is the OS's own.
#[test]
fn removing_a_file_takes_no_folder() {
    let dir = TestDir::new("disk_no_folder");
    std::fs::create_dir(dir.join("empty")).unwrap();
    let refused = disk::remove_file(dir.join("empty")).expect_err("it's a folder");
    assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(disk::is_dir(dir.join("empty")));
}

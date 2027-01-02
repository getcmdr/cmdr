use std::collections::BTreeMap;
use std::fs;

use super::*;
use crate::testing::TestDir;

fn fixture() -> TestDir {
    let dir = TestDir::new("dir_read");
    fs::write(dir.join("a.txt"), b"a").expect("write a.txt");
    fs::create_dir(dir.join("sub")).expect("mkdir sub");
    fs::write(dir.join("sub").join("b.txt"), b"bb").expect("write b.txt");
    dir
}

fn kinds(listing: ReadDir) -> BTreeMap<String, &'static str> {
    listing
        .map(|entry| {
            let entry = entry.expect("entry");
            let ft = entry.file_type().expect("file type");
            let kind = if ft.is_dir() {
                "dir"
            } else if ft.is_symlink() {
                "link"
            } else if ft.is_file() {
                "file"
            } else {
                "other"
            };
            (entry.file_name().to_string_lossy().into_owned(), kind)
        })
        .collect()
}

#[test]
fn lists_every_entry_without_dot_and_dot_dot() {
    let dir = fixture();
    let got = kinds(read_dir(&dir).expect("open"));
    let want = BTreeMap::from([("a.txt".to_owned(), "file"), ("sub".to_owned(), "dir")]);
    assert_eq!(got, want);
}

#[test]
fn an_entry_answers_its_path_and_metadata_like_std() {
    let dir = fixture();
    let entry = read_dir(&dir)
        .expect("open")
        .map(|e| e.expect("entry"))
        .find(|e| e.file_name() == "a.txt")
        .expect("a.txt is listed");
    assert_eq!(entry.path(), dir.join("a.txt"));
    assert_eq!(entry.metadata().expect("metadata").len(), 1);
}

#[cfg(unix)]
#[test]
fn a_link_is_listed_as_the_link() {
    let dir = fixture();
    std::os::unix::fs::symlink(dir.join("sub"), dir.join("link")).expect("symlink");
    let got = kinds(read_dir(&dir).expect("open"));
    assert_eq!(got.get("link"), Some(&"link"));
}

#[test]
fn a_missing_folder_answers_not_found() {
    let dir = TestDir::new("dir_read_missing");
    let err = read_dir(dir.join("nope")).expect_err("nothing to open");
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

#[test]
fn a_clean_close_answers_ok() {
    let dir = fixture();
    read_dir(&dir).expect("open").close().expect("a healthy stream closes");
}

/// The drive left mid-listing: `closedir` answers `ENXIO`. The stream really closes first,
/// so the test leaks nothing.
#[cfg(unix)]
fn refuse_like_a_departed_drive(dir: std::ptr::NonNull<libc::DIR>) -> io::Result<()> {
    platform::CLOSEDIR(dir)?;
    Err(io::Error::from_raw_os_error(libc::ENXIO))
}

#[cfg(unix)]
fn interrupted_close(dir: std::ptr::NonNull<libc::DIR>) -> io::Result<()> {
    platform::CLOSEDIR(dir)?;
    Err(io::Error::from_raw_os_error(libc::EINTR))
}

/// getcmdr/cmdr-reports#140: `std`'s reader panicked right here, on drop.
#[cfg(unix)]
#[test]
fn a_refused_close_on_drop_is_a_non_event() {
    let dir = fixture();
    let listing = read_dir_closing_with(&dir, refuse_like_a_departed_drive).expect("open");
    let got = kinds(listing); // consumes and drops the listing
    assert_eq!(got.len(), 2, "every entry still arrives");
}

#[cfg(unix)]
#[test]
fn a_refused_close_is_dropped_mid_listing_too() {
    let dir = fixture();
    let mut listing = read_dir_closing_with(&dir, refuse_like_a_departed_drive).expect("open");
    let _first = listing.next().expect("one entry").expect("readable");
    drop(listing);
}

#[cfg(unix)]
#[test]
fn an_explicit_close_answers_the_refusal_typed() {
    let dir = fixture();
    let listing = read_dir_closing_with(&dir, refuse_like_a_departed_drive).expect("open");
    let err = listing.close().expect_err("the OS refused");
    assert_eq!(err.errno(), Some(libc::ENXIO));
    assert_eq!(err.class(), Some(OsErrorClass::DeviceNotConfigured));
}

#[cfg(unix)]
#[test]
fn an_interrupted_close_counts_as_closed() {
    let dir = fixture();
    let listing = read_dir_closing_with(&dir, interrupted_close).expect("open");
    listing.close().expect("EINTR released the stream, as std agrees");
}

#[test]
fn remove_dir_all_removes_the_whole_tree() {
    let dir = fixture();
    let target = dir.join("sub");
    fs::create_dir(target.join("deeper")).expect("mkdir deeper");
    fs::write(target.join("deeper").join("c"), b"c").expect("write c");
    remove_dir_all(&target).expect("remove");
    assert!(!target.exists());
    assert!(dir.join("a.txt").exists(), "a sibling stays");
}

#[cfg(unix)]
#[test]
fn remove_dir_all_removes_a_link_and_never_its_target() {
    let dir = fixture();
    let link = dir.join("link");
    std::os::unix::fs::symlink(dir.join("sub"), &link).expect("symlink");
    remove_dir_all(&link).expect("remove the link");
    assert!(fs::symlink_metadata(&link).is_err());
    assert!(dir.join("sub").join("b.txt").exists(), "the target keeps its files");
}

#[cfg(unix)]
#[test]
fn remove_dir_all_never_follows_a_link_inside_the_tree() {
    let dir = fixture();
    let keep = TestDir::new("dir_read_keep");
    fs::write(keep.join("precious"), b"p").expect("write precious");
    std::os::unix::fs::symlink(&keep, dir.join("sub").join("out")).expect("symlink");
    remove_dir_all(dir.join("sub")).expect("remove");
    assert!(keep.join("precious").exists());
}

#[test]
fn remove_dir_all_answers_not_found_for_a_missing_root() {
    let dir = TestDir::new("dir_read_rm_missing");
    let err = remove_dir_all(dir.join("nope")).expect_err("nothing there");
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

#[cfg(unix)]
#[test]
fn remove_dir_all_finishes_through_refused_closes() {
    let dir = fixture();
    let target = dir.join("sub");
    fs::create_dir(target.join("deeper")).expect("mkdir deeper");
    platform::remove_dir_all_closing_with(&target, refuse_like_a_departed_drive).expect("remove");
    assert!(!target.exists());
}

#[test]
fn an_empty_folder_goes_and_one_with_only_a_dotted_file_stays() {
    use crate::os_error::OsErrorClass;
    let dir = TestDir::new("remove_empty_dir");
    let folder = dir.join("folder");
    fs::create_dir(&folder).expect("mkdir");
    fs::write(folder.join("._x"), b"the only copy").expect("write");

    let refused = remove_empty_dir(&folder).expect_err("it holds a file");

    assert_eq!(refused.kind(), io::ErrorKind::DirectoryNotEmpty);
    // With the OS's own code, which a volume's caller reads it by.
    assert_eq!(OsErrorClass::of_io(&refused), Some(OsErrorClass::NotEmpty));
    fs::remove_file(folder.join("._x")).expect("still there");
    remove_empty_dir(&folder).expect("empty now");
    let gone = remove_empty_dir(&folder).expect_err("nothing there");
    assert_eq!(gone.kind(), io::ErrorKind::NotFound);
}

/// Looking into a link looks into what it leads to, so the answer is about the link: never "gone" for
/// a dangling one, never "not empty" for a full target.
#[cfg(unix)]
#[test]
fn a_link_is_no_empty_folder_wherever_it_leads() {
    let dir = fixture();
    fs::create_dir(dir.join("empty")).expect("mkdir");
    for target in ["sub", "empty", "nowhere", "a.txt"] {
        let link = dir.join("link");
        std::os::unix::fs::symlink(dir.join(target), &link).expect("symlink");
        let refused = remove_empty_dir(&link).expect_err("a link");
        assert_eq!(refused.kind(), io::ErrorKind::NotADirectory, "{target}");
        fs::remove_file(&link).expect("the link stays");
    }
    assert!(dir.join("empty").exists() && dir.join("sub/b.txt").exists());
}

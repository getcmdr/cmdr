//! Attributes in NTFS streams, against real NTFS.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::extra_streams::{carry_other_streams_at, wears_every_stream_of};
use crate::metadata::stream_names::{afp_info_with, finder_info_in};
use crate::metadata::{
    CarriedMetadata, ClassOutcome, FORK_STREAM_THRESHOLD, LocalCarried, StagedItem, StagedTimes, Xattr, apply_staged,
    apply_staged_local, remove_xattr_at, set_xattr_at, xattr_at, xattr_names_at,
};
use crate::testing::TestDir;

const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";
const TAGS_STREAM: &str = "com.apple.metadata\u{F022}_kMDItemUserTags";
const COMMENT: &str = "com.apple.metadata:kMDItemFinderComment";
const FINDER_INFO: &str = "com.apple.FinderInfo";
const FORK: &str = "com.apple.ResourceFork";

fn stream(item: &Path, name: &str) -> PathBuf {
    let mut path = item.as_os_str().to_owned();
    path.push(":");
    path.push(name);
    path.into()
}

fn long_ago() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_500_000_000)
}

/// Dates `item` (a folder too) long ago, so any stamp since shows.
fn date(item: &Path) {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES};
    OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(item)
        .and_then(|handle| {
            handle.set_times(
                std::fs::FileTimes::new()
                    .set_modified(long_ago())
                    .set_accessed(long_ago()),
            )
        })
        .expect("the fixture's date");
}

fn modified(item: &Path) -> SystemTime {
    std::fs::symlink_metadata(item).unwrap().modified().unwrap()
}

fn set(item: &Path, name: &str, value: &[u8]) -> std::io::Result<()> {
    set_xattr_at(item, name.as_ref(), value)
}

fn get(item: &Path, name: &str) -> Option<Vec<u8>> {
    xattr_at(item, name.as_ref()).expect("a readable attribute")
}

fn names(item: &Path) -> Vec<OsString> {
    let mut names = xattr_names_at(item).expect("a list");
    names.sort();
    names
}

fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link, target])
        .output()
        .is_ok_and(|output| output.status.success());
    assert!(made, "mklink /J");
}

/// Every write a tag can take, on a file and on a folder, each leaving Modified where it was.
#[test]
fn an_attribute_lands_in_its_stream_and_no_date_moves() {
    let dir = TestDir::new("windows_xattrs_dates");
    let file = dir.join("photo.jpg");
    std::fs::write(&file, b"its own bytes").unwrap();
    let folder = dir.join("album");
    std::fs::create_dir(&folder).unwrap();
    for item in [&file, &folder] {
        date(item);
        let unmoved = |step: &str| assert_eq!(modified(item), long_ago(), "{step} moved Modified of {item:?}");

        set(item, TAGS, b"a longer value").unwrap();
        unmoved("a new attribute");
        assert_eq!(std::fs::read(stream(item, TAGS_STREAM)).unwrap(), b"a longer value");
        set(item, TAGS, b"short").unwrap();
        unmoved("a shorter one");
        assert_eq!(get(item, TAGS).as_deref(), Some(&b"short"[..]));
        set(item, TAGS, &[7; 100_000]).unwrap();
        unmoved("a long one");
        assert_eq!(get(item, TAGS), Some(vec![7; 100_000]));
        set(item, COMMENT, b"").unwrap();
        unmoved("an empty one");
        assert_eq!(names(item), [TAGS, COMMENT]);

        remove_xattr_at(item, TAGS.as_ref()).unwrap();
        unmoved("a removal");
        assert_eq!(get(item, TAGS), None);
        remove_xattr_at(item, TAGS.as_ref()).expect("one that's gone is done");
        unmoved("a removal of nothing");
        assert_eq!(names(item), [COMMENT]);

        // What all this holds back: a plain write to a stream dates its item now.
        std::fs::write(stream(item, "plain"), "x").unwrap();
        assert_ne!(modified(item), long_ago(), "NTFS dates {item:?} for a stream");
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"its own bytes");
}

/// Another handle holds the value so it can be read and not written: what a disk that fails halfway
/// comes down to.
#[test]
fn a_write_that_fails_keeps_the_old_value_and_the_date() {
    let dir = TestDir::new("windows_xattrs_failed");
    let file = dir.join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    set(&file, TAGS, b"the old value").unwrap();
    date(&file);
    let held = std::fs::File::open(stream(&file, TAGS_STREAM)).unwrap();
    held.lock_shared().unwrap();
    assert!(set(&file, TAGS, b"a new value that is longer").is_err());
    held.unlock().unwrap();
    drop(held);
    assert_eq!(get(&file, TAGS).as_deref(), Some(&b"the old value"[..]));
    assert_eq!(modified(&file), long_ago());
}

/// A write holds the old value to put back, so one too long to hold is never begun.
#[test]
fn a_value_too_long_to_put_back_is_not_written_over() {
    let dir = TestDir::new("windows_xattrs_too_long");
    let file = dir.join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    let fork = vec![7u8; (16 << 20) + 1];
    set(&file, FORK, &fork).unwrap();
    assert_eq!(
        set(&file, FORK, b"a new fork").unwrap_err().kind(),
        ErrorKind::FileTooLarge
    );
    assert!(get(&file, FORK) == Some(fork), "the old fork, whole");
}

/// ❗ Nothing of another program's is listed, read, replaced, or removed, even when asked by name.
#[test]
fn another_programs_streams_are_out_of_reach() {
    let dir = TestDir::new("windows_xattrs_foreign");
    let file = dir.join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    let foreign = ["Zone.Identifier", "com.dropbox.attrs", "tags", "com.apple.FinderInfo"];
    for name in foreign {
        std::fs::write(stream(&file, name), name).unwrap();
    }
    set(&file, TAGS, b"red").unwrap();
    assert_eq!(names(&file), [TAGS]);
    for name in ["Zone.Identifier", "com.dropbox.attrs", "tags"] {
        assert_eq!(get(&file, name), None, "{name}");
        assert_eq!(set(&file, name, b"ours").unwrap_err().kind(), ErrorKind::Unsupported);
        remove_xattr_at(&file, name.as_ref()).expect("no such attribute, so nothing to do");
    }
    assert_eq!(get(&file, FINDER_INFO), None);
    remove_xattr_at(&file, FINDER_INFO.as_ref()).unwrap();
    for name in foreign {
        assert_eq!(std::fs::read(stream(&file, name)).unwrap(), name.as_bytes(), "{name}");
    }

    // NTFS ignores case in a stream's name, so this one stands in the way.
    std::fs::write(stream(&file, "COM.APPLE.NOTE"), "theirs").unwrap();
    assert_eq!(get(&file, "com.apple.note"), None);
    assert_eq!(
        set(&file, "com.apple.note", b"ours").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    remove_xattr_at(&file, "com.apple.note".as_ref()).unwrap();
    assert_eq!(std::fs::read(stream(&file, "COM.APPLE.NOTE")).unwrap(), b"theirs");
}

#[test]
fn finder_info_and_the_fork_sit_where_macs_look() {
    let dir = TestDir::new("windows_xattrs_afp");
    let file = dir.join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    set(&file, FINDER_INFO, &[5; 32]).unwrap();
    set(&file, FORK, b"a fork").unwrap();
    assert_eq!(names(&file), [FINDER_INFO, FORK]);
    assert_eq!(std::fs::read(stream(&file, "AFP_Resource")).unwrap(), b"a fork");
    let info = stream(&file, "AFP_AfpInfo");
    let mut whole = std::fs::read(&info).unwrap();
    assert_eq!(finder_info_in(&whole), Some(vec![5; 32]));

    // What a server keeps beside it stays.
    whole[12..16].copy_from_slice(&[1, 2, 3, 4]);
    std::fs::write(&info, &whole).unwrap();
    set(&file, FINDER_INFO, &[6; 32]).unwrap();
    assert_eq!(std::fs::read(&info).unwrap(), afp_info_with(&whole, &[6; 32]).unwrap());
    assert_eq!(get(&file, FINDER_INFO), Some(vec![6; 32]));

    // Bytes that aren't one are nobody's to hand out or write over.
    std::fs::write(&info, b"something else").unwrap();
    assert!(xattr_at(&file, FINDER_INFO.as_ref()).is_err());
    assert!(set(&file, FINDER_INFO, &[7; 32]).is_err());
    assert_eq!(std::fs::read(&info).unwrap(), b"something else");

    // How a cleared one looks.
    std::fs::write(&info, b"").unwrap();
    std::fs::write(stream(&file, "AFP_Resource"), b"").unwrap();
    assert!(names(&file).is_empty());
    set(&file, FINDER_INFO, &[8; 32]).unwrap();
    assert_eq!(get(&file, FINDER_INFO), Some(vec![8; 32]));
}

/// A link has attributes of its own, and its target never hears of them.
#[test]
fn a_links_attributes_are_its_own() {
    let dir = TestDir::new("windows_xattrs_links");
    let (folder, folder_link) = (dir.join("folder"), dir.join("folder link"));
    std::fs::create_dir(&folder).unwrap();
    junction(&folder_link, &folder);
    let mut pairs = vec![(folder, folder_link)];
    let (file, file_link) = (dir.join("a.txt"), dir.join("file link"));
    std::fs::write(&file, b"x").unwrap();
    if std::os::windows::fs::symlink_file(&file, &file_link).is_ok() {
        pairs.push((file, file_link));
    }
    for (target, link) in pairs {
        set(&target, TAGS, b"the target's").unwrap();
        assert_eq!(get(&link, TAGS), None, "{link:?}");
        set(&link, TAGS, b"the link's").unwrap();
        assert_eq!(get(&link, TAGS).as_deref(), Some(&b"the link's"[..]));
        assert_eq!(names(&link), [TAGS]);
        remove_xattr_at(&link, TAGS.as_ref()).unwrap();
        assert_eq!(get(&target, TAGS).as_deref(), Some(&b"the target's"[..]));
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink(), "still a link");
    }
}

/// As on a Mac: a file nobody may write takes no attribute, and keeps the ones it has. NTFS holds a
/// read-only folder to the same, though the bit is only Explorer's marker there.
#[test]
fn a_read_only_item_keeps_its_attributes_and_takes_none() {
    let dir = TestDir::new("windows_xattrs_read_only");
    let file = dir.join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    let folder = dir.join("customized");
    std::fs::create_dir(&folder).unwrap();
    for item in [&file, &folder] {
        set(item, TAGS, b"red").unwrap();
        super::set_attributes(item, 0x1).unwrap();
        for (name, value) in [(TAGS, b"blue"), (COMMENT, b"note")] {
            assert_eq!(
                set(item, name, value).unwrap_err().kind(),
                ErrorKind::PermissionDenied,
                "{item:?}"
            );
        }
        assert_eq!(names(item), [TAGS]);
        assert_eq!(get(item, TAGS).as_deref(), Some(&b"red"[..]));
        super::set_attributes(item, 0x80).unwrap();
    }
    super::set_attributes(&file, 0x1).unwrap();
    let removed = remove_xattr_at(&file, TAGS.as_ref());
    assert_eq!(removed.unwrap_err().kind(), ErrorKind::PermissionDenied);
    super::set_attributes(&file, 0x80).unwrap();
}

#[test]
fn nothing_is_made_where_nothing_is() {
    let dir = TestDir::new("windows_xattrs_missing");
    let missing = dir.join("missing.txt");
    assert_eq!(set(&missing, TAGS, b"x").unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(
        xattr_at(&missing, TAGS.as_ref()).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        remove_xattr_at(&missing, TAGS.as_ref()).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(!missing.exists());
}

/// A copy's half: what it reads off a source goes on the staged file, and the dates it set stay. A
/// name with no place is a refusal the copy counts, and costs the others nothing.
#[test]
fn a_copy_puts_a_sources_attributes_on_its_staged_file() {
    let dir = TestDir::new("windows_xattrs_staged");
    let (source, staged) = (dir.join("source"), dir.join("staged"));
    std::fs::write(&source, b"x").unwrap();
    set(&source, TAGS, b"red").unwrap();
    let mut fork = vec![7u8; usize::try_from(FORK_STREAM_THRESHOLD).unwrap() + 123];
    *fork.last_mut().unwrap() = 8;
    set(&source, FORK, &fork).unwrap();

    let from = std::fs::File::open(&source).unwrap();
    let carried = LocalCarried::read(&from, &from.metadata().unwrap());
    assert_eq!(
        carried.streamed_fork_len(),
        Some(fork.len() as u64),
        "too large to hold"
    );
    let onto = std::fs::File::create(&staged).unwrap();
    let times = StagedTimes {
        modified: Some(long_ago()),
        accessed: None,
    };
    assert_eq!(
        apply_staged_local(StagedItem::File(&onto), &carried, times).xattrs,
        ClassOutcome::Kept
    );
    drop(onto);
    assert_eq!(get(&staged, TAGS).as_deref(), Some(&b"red"[..]));
    assert!(get(&staged, FORK) == Some(fork), "the fork, whole");
    assert_eq!(modified(&staged), long_ago());

    let two = |name: &str| CarriedMetadata {
        xattrs: [name, COMMENT]
            .map(|name| Xattr {
                name: name.into(),
                value: b"v".to_vec(),
            })
            .into(),
        ..CarriedMetadata::default()
    };
    let put = |name| apply_staged(StagedItem::Path(&staged), &two(name), StagedTimes::default()).xattrs;
    assert_eq!(put("org.example.app"), ClassOutcome::Refused);
    assert_eq!(get(&staged, COMMENT).as_deref(), Some(&b"v"[..]));
    assert_eq!(put("user.app"), ClassOutcome::Kept);
}

/// What no attribute covers goes along byte for byte, and an attribute is left to the metadata.
#[test]
fn the_other_streams_are_carried_beside_the_attributes() {
    let dir = TestDir::new("windows_xattrs_others");
    let (from, to) = (dir.join("from"), dir.join("to"));
    for folder in [&from, &to] {
        std::fs::create_dir(folder).unwrap();
    }
    std::fs::write(stream(&from, "theirs"), vec![3u8; 3 << 20]).unwrap();
    std::fs::write(stream(&from, "Zone.Identifier"), "[ZoneTransfer]").unwrap();
    set(&from, TAGS, b"red").unwrap();
    date(&to);
    assert!(carry_other_streams_at(&from, &to));
    assert_eq!(modified(&to), long_ago());
    assert_eq!(std::fs::read(stream(&to, "theirs")).unwrap(), vec![3u8; 3 << 20]);
    assert_eq!(
        std::fs::read(stream(&to, "Zone.Identifier")).unwrap(),
        b"[ZoneTransfer]"
    );
    assert_eq!(get(&to, TAGS), None);
    assert!(!wears_every_stream_of(&to, &from), "the tags are still missing");
    set(&to, TAGS, b"red").unwrap();
    assert!(wears_every_stream_of(&to, &from));

    // A cleared attribute is none, so a copy without it lacks nothing.
    std::fs::write(stream(&from, "AFP_AfpInfo"), b"").unwrap();
    std::fs::write(stream(&from, "AFP_Resource"), b"").unwrap();
    assert!(wears_every_stream_of(&to, &from));
    std::fs::write(stream(&from, "AFP_Resource"), b"a fork").unwrap();
    assert!(!wears_every_stream_of(&to, &from));
}

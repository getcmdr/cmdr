//! A list save that doesn't land reaches the person (#1502): it answers a typed reason, queues
//! one notice per list, and "Try again" writes the change once the cause is gone.
//!
//! ❗ The queue is process-wide, so only [`a_save_that_doesnt_land_is_announced_and_can_be_retried`]
//! takes it; the other cells assert on answers alone. Each cell uses a list of its own, since
//! the pending saves are keyed by list.

use std::fs;

use super::*;
use crate::test_support::TestDir;

#[derive(Serialize)]
struct Store {
    servers: Vec<&'static str>,
}

const STORE: Store = Store { servers: Vec::new() };

/// A path whose parent is a FILE, so creating the folder and writing both refuse, on every OS.
fn blocked_path(dir: &TestDir, name: &str) -> (PathBuf, PathBuf) {
    let blocker = dir.join(format!("{name}-blocker"));
    fs::write(&blocker, b"not a folder").expect("write the blocker");
    (blocker.join("list.json"), blocker)
}

#[test]
fn a_save_that_doesnt_land_is_announced_and_can_be_retried() {
    let dir = TestDir::new("unsaved_list_retry");
    let (path, blocker) = blocked_path(&dir, "retry");
    let store = Store {
        servers: vec!["testnas.local"],
    };

    assert_eq!(
        save_list(&path, SavedList::NfsPlaces, &store),
        Err(UnsavedReason::Other)
    );
    assert_eq!(
        save_list(&path, SavedList::NfsPlaces, &store),
        Err(UnsavedReason::Other)
    );
    let queued: Vec<UnsavedList> = take_queued()
        .into_iter()
        .filter(|u| u.list == SavedList::NfsPlaces)
        .collect();
    assert_eq!(
        queued,
        vec![UnsavedList {
            list: SavedList::NfsPlaces,
            reason: UnsavedReason::Other
        }],
        "two failed saves of one list are one notice"
    );

    assert_eq!(
        retry(SavedList::NfsPlaces),
        SaveRetry::Unsaved {
            reason: UnsavedReason::Other
        }
    );
    assert!(
        take_queued().iter().all(|u| u.list != SavedList::NfsPlaces),
        "a retry answers the toast, it doesn't queue another"
    );

    fs::remove_file(&blocker).expect("remove the blocker");
    assert_eq!(retry(SavedList::NfsPlaces), SaveRetry::Saved);
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).expect("the list landed")).expect("JSON");
    assert_eq!(written["servers"][0], "testnas.local");
    assert_eq!(retry(SavedList::NfsPlaces), SaveRetry::NothingPending);
}

#[test]
fn a_later_save_that_lands_supersedes_the_pending_one() {
    let dir = TestDir::new("unsaved_list_supersede");
    let (path, blocker) = blocked_path(&dir, "supersede");
    assert!(save_list(&path, SavedList::WebdavCertificates, &STORE).is_err());

    fs::remove_file(&blocker).expect("remove the blocker");
    save_list(&path, SavedList::WebdavCertificates, &STORE).expect("the save lands");
    assert_eq!(retry(SavedList::WebdavCertificates), SaveRetry::NothingPending);
}

#[test]
fn reasons_come_from_the_typed_error() {
    assert_eq!(UnsavedReason::of(&StateWriteError::NotLoaded), UnsavedReason::NotLoaded);
    assert_eq!(
        UnsavedReason::of(&StateWriteError::Io(std::io::ErrorKind::StorageFull.into())),
        UnsavedReason::DiskFull
    );
    assert_eq!(
        UnsavedReason::of(&StateWriteError::Io(std::io::ErrorKind::NotFound.into())),
        UnsavedReason::Other
    );
}

#[cfg(unix)] // POSIX errno numbers.
#[test]
fn a_refusal_or_a_full_disk_reads_as_such() {
    let io = |code| StateWriteError::Io(std::io::Error::from_raw_os_error(code));
    assert_eq!(UnsavedReason::of(&io(libc::EACCES)), UnsavedReason::Blocked);
    assert_eq!(UnsavedReason::of(&io(libc::EPERM)), UnsavedReason::Blocked);
    assert_eq!(UnsavedReason::of(&io(libc::ENOSPC)), UnsavedReason::DiskFull);
    assert_eq!(UnsavedReason::of(&io(libc::EDQUOT)), UnsavedReason::DiskFull);
}

/// The Windows case #1502 is about: another program holds the list open without delete sharing
/// past the rename's retry, so the save answers `Blocked` and the change stays pending until the
/// hold ends.
#[cfg(windows)]
#[test]
fn a_list_held_by_another_program_answers_blocked_and_retries_once_it_lets_go() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let dir = TestDir::new("unsaved_list_held");
    let path = dir.join("list.json");
    fs::write(&path, b"{}").expect("seed the list");
    let hold = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&path)
        .expect("hold the list");

    assert_eq!(
        save_list(&path, SavedList::SmbLinkConsents, &STORE),
        Err(UnsavedReason::Blocked)
    );
    drop(hold);
    assert_eq!(retry(SavedList::SmbLinkConsents), SaveRetry::Saved);
}

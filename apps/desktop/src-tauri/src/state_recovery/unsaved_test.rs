//! A list save that doesn't land reaches the person (#1502): it names the change, stays until the
//! change is on disk, and "Try again" writes it once the cause is gone. What only Cmdr changed
//! raises nothing.
//!
//! The pending saves are keyed by list and process-wide, so each cell uses a list of its own.

use std::fs;

use serde_json::json;

use super::*;
use crate::test_support::TestDir;

#[derive(Serialize, Deserialize)]
struct Server {
    name: String,
    pinned: bool,
    last_connected: u32,
}

#[derive(Serialize, Deserialize)]
struct Store {
    servers: Vec<Server>,
}

impl PersonList for Store {
    const ORDERED: bool = true;

    fn person_entries(&self) -> Vec<PersonEntry> {
        self.servers
            .iter()
            .map(|server| PersonEntry {
                id: server.name.clone(),
                label: Some(server.name.clone()),
                set: json!(server.pinned),
            })
            .collect()
    }
}

fn store(names: &[&str]) -> Store {
    let servers = names
        .iter()
        .map(|name| Server {
            name: name.to_string(),
            pinned: false,
            last_connected: 0,
        })
        .collect();
    Store { servers }
}

/// A list on disk whose next saves don't land: a folder sits where the temp file goes.
struct Blocked {
    _dir: TestDir,
    path: PathBuf,
}

impl Blocked {
    fn new(name: &str, landed: &Store) -> Self {
        let dir = TestDir::new(name);
        let path = dir.join("list.json");
        fs::write(&path, serde_json::to_vec(landed).expect("JSON")).expect("seed the list");
        let blocked = Self { _dir: dir, path };
        blocked.block();
        blocked
    }

    fn block(&self) {
        fs::create_dir(self.path.with_extension("json.tmp")).expect("block the temp file");
    }

    fn unblock(&self) {
        fs::remove_dir(self.path.with_extension("json.tmp")).expect("unblock the temp file");
    }
}

fn unsaved(list: SavedList) -> Option<UnsavedList> {
    unsaved_lists().into_iter().find(|unsaved| unsaved.list == list)
}

fn change(list: SavedList) -> Option<UnsavedChange> {
    unsaved(list).map(|unsaved| unsaved.change)
}

#[test]
fn a_save_that_doesnt_land_names_the_change_until_a_retry_lands_it() {
    let list = SavedList::NfsPlaces;
    let file = Blocked::new("unsaved_list_retry", &store(&[]));

    save_list(&file.path, list, &store(&["testnas.local"])).expect_err("blocked");
    let name = "testnas.local".to_string();
    assert_eq!(change(list), Some(UnsavedChange::Added { name }));
    assert!(matches!(retry(list), SaveRetry::Unsaved { .. }));
    assert!(unsaved(list).is_some(), "still unsaved");

    file.unblock();
    assert_eq!(retry(list), SaveRetry::Saved);
    let written: Store = serde_json::from_slice(&fs::read(&file.path).expect("the list landed")).expect("JSON");
    assert_eq!(written.servers[0].name, "testnas.local");
    assert_eq!(unsaved(list), None);
    assert_eq!(retry(list), SaveRetry::NothingPending);
}

/// ❗ The notice stood for 13 hours over a list that had saved a minute after it.
#[test]
fn a_later_save_that_lands_closes_the_notice() {
    let list = SavedList::WebdavServers;
    let file = Blocked::new("unsaved_list_supersede", &store(&[]));
    save_list(&file.path, list, &store(&["a"])).expect_err("blocked");
    assert!(unsaved(list).is_some());

    file.unblock();
    save_list(&file.path, list, &store(&["a", "b"])).expect("the save lands");
    assert_eq!(unsaved(list), None);
}

#[test]
fn a_change_only_cmdr_made_raises_no_notice() {
    let list = SavedList::SftpServers;
    let file = Blocked::new("unsaved_list_bookkeeping", &store(&["a"]));
    let mut touched = store(&["a"]);
    touched.servers[0].last_connected = 7;

    save_list(&file.path, list, &touched).expect_err("blocked");
    assert_eq!(unsaved(list), None);
    assert_eq!(pending_json(&file.path), None);
}

/// Bookkeeping after an unsaved change keeps the notice as it was, and "Try again" writes both.
#[test]
fn bookkeeping_after_an_unsaved_change_keeps_one_notice_and_joins_the_retry() {
    let list = SavedList::S3Places;
    let file = Blocked::new("unsaved_list_joined", &store(&[]));
    save_list(&file.path, list, &store(&["a"])).expect_err("blocked");
    let first = unsaved(list);

    let mut touched = store(&["a"]);
    touched.servers[0].last_connected = 7;
    save_list(&file.path, list, &touched).expect_err("blocked");
    assert_eq!(unsaved(list), first, "a closed notice stays closed");

    file.unblock();
    assert_eq!(retry(list), SaveRetry::Saved);
    let written: Store = serde_json::from_slice(&fs::read(&file.path).expect("read")).expect("JSON");
    assert_eq!(written.servers[0].last_connected, 7);
}

#[test]
fn a_new_change_is_a_new_notice_and_taking_it_all_back_closes_it() {
    let list = SavedList::SftpHostKeys;
    let file = Blocked::new("unsaved_list_serial", &store(&["a"]));
    save_list(&file.path, list, &store(&["a", "b"])).expect_err("blocked");
    let first = unsaved(list).expect("unsaved");
    save_list(&file.path, list, &store(&["a", "b", "c"])).expect_err("blocked");
    let second = unsaved(list).expect("unsaved");
    assert!(second.serial > first.serial);
    assert_eq!(second.change, UnsavedChange::Other, "two additions have no one name");

    save_list(&file.path, list, &store(&["a"])).expect_err("blocked");
    assert_eq!(unsaved(list), None);
}

#[test]
fn each_kind_of_change_is_named() {
    let named = |landed: &Store, wanted: &Store| {
        ListDiff::between::<Store>(&landed.person_entries(), &wanted.person_entries()).map(|diff| diff.change())
    };
    let name = |name: &str| name.to_string();
    let mut pinned = store(&["a", "b"]);
    pinned.servers[1].pinned = true;

    assert_eq!(named(&store(&["a"]), &store(&["a"])), None);
    assert_eq!(
        named(&store(&["a", "b"]), &store(&["a"])),
        Some(UnsavedChange::Removed { name: name("b") })
    );
    assert_eq!(
        named(&store(&["a", "b"]), &pinned),
        Some(UnsavedChange::Changed { name: name("b") })
    );
    assert_eq!(
        named(&store(&["old address"]), &store(&["new address"])),
        Some(UnsavedChange::Changed {
            name: name("new address")
        })
    );
    assert_eq!(
        named(&store(&["a", "b"]), &store(&["b", "a"])),
        Some(UnsavedChange::Other)
    );
}

#[test]
fn what_cmdr_seeds_raises_no_notice() {
    let list = SavedList::Favorites;
    let file = Blocked::new("unsaved_list_seeds", &store(&[]));
    save_seeded_list(&file.path, list, &store(&["a"])).expect_err("blocked");
    assert_eq!(unsaved(list), None);
}

/// A file that can't be compared can't clear the person of having changed something.
#[test]
fn a_list_that_cant_be_compared_still_raises_the_notice() {
    let list = SavedList::WebdavCertificates;
    let file = Blocked::new("unsaved_list_unknown", &store(&[]));
    fs::write(&file.path, b"{\"trunc").expect("damage the list");
    save_list(&file.path, list, &store(&["a"])).expect_err("blocked");
    assert_eq!(change(list), Some(UnsavedChange::Other));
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
    fs::write(&path, br#"{"servers":[]}"#).expect("seed the list");
    let hold = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&path)
        .expect("hold the list");

    assert_eq!(
        save_list(&path, SavedList::SmbLinkConsents, &store(&["testnas.local"])),
        Err(UnsavedReason::Blocked)
    );
    drop(hold);
    assert_eq!(retry(SavedList::SmbLinkConsents), SaveRetry::Saved);
}

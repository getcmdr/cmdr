//! A list the person built whose save didn't land, as they hear about it (#1502).
//!
//! Each list writes through [`save_list`]: the saved-server and trust lists by way of
//! `network::server_list_file::save`, favorites, and both preset stores. A write that doesn't
//! land (another program held the file past `durable_write_json`'s retry, a full disk, a file
//! this session couldn't read) is compared with what's on disk ([`super::person_list`]). When the
//! person would see a difference, the JSON stays as the list's pending save and
//! [`unsaved_lists`] names the change; a difference only Cmdr knows about (a last-connected time)
//! is logged, and the next save carries it.
//!
//! The main window shows exactly what [`unsaved_lists`] answers, asking at start and on each
//! [`UnsavedListsChanged`], so a later save that lands also closes the notice. "Try again" calls
//! [`retry`], which writes the pending JSON again.
//!
//! ❗ The notice is the ONE place a failed list save reaches the person. The lists' mutators
//! (`remember`, `set_pinned`, `forget`, a preset's save, ...) don't hand it back up to their IPC
//! commands, so a dialog never reports the same failure a second time beside the toast.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_specta::Event;

use super::person_list::{ListDiff, PersonEntry, PersonList, UnsavedChange};
use super::{LOG_TARGET, StateWriteError};
use crate::ignore_poison::IgnorePoison;

/// One list the person built, as the unsaved-change notice names it. Each is one file in the
/// app data dir, the same one a `StateFile` of the same name names in the recovery notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SavedList {
    Favorites,
    MultiRenamePresets,
    SyncPresets,
    S3Places,
    NfsPlaces,
    SftpServers,
    WebdavServers,
    SmbShares,
    SmbServers,
    SftpHostKeys,
    SmbLinkConsents,
    WebdavCertificates,
}

/// Why a list's save didn't land, as much as the person can act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UnsavedReason {
    /// The file didn't read when this session loaded it and couldn't be set aside, so Cmdr
    /// doesn't write over it (`StateWriteError::NotLoaded`). Trying again changes nothing.
    NotLoaded,
    /// The OS kept Cmdr from replacing the file past the rename's retry: on Windows, most often
    /// another program holding it (an antivirus scanner, a backup tool, an indexer), which a
    /// sharing violation or a refused replace both mean; elsewhere, the file's permissions.
    Blocked,
    /// The disk or the account's quota is full.
    DiskFull,
    /// Anything else the OS refused.
    Other,
}

impl UnsavedReason {
    /// Classifies by the OS error's typed class, ❌ never its message.
    pub fn of(err: &StateWriteError) -> Self {
        use cmdr_fs::os_error::OsErrorClass;
        match err {
            StateWriteError::NotLoaded => UnsavedReason::NotLoaded,
            StateWriteError::Io(e) => match OsErrorClass::of_io(e) {
                Some(OsErrorClass::InUseByAnotherApp | OsErrorClass::AccessDenied | OsErrorClass::NotPermitted) => {
                    UnsavedReason::Blocked
                }
                Some(OsErrorClass::NoSpace | OsErrorClass::QuotaExceeded) => UnsavedReason::DiskFull,
                _ if e.kind() == std::io::ErrorKind::StorageFull => UnsavedReason::DiskFull,
                _ => UnsavedReason::Other,
            },
        }
    }
}

/// One list with a change that didn't save, as the person hears about it. ❌ Never log one: the
/// change carries a name the person typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnsavedList {
    pub list: SavedList,
    pub reason: UnsavedReason,
    pub change: UnsavedChange,
    /// Goes up when what's unsaved changes, so a notice the person closed comes back for a new
    /// change and stays closed for the same one.
    pub serial: u32,
}

/// What "Try again" did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SaveRetry {
    /// The pending change is on disk now.
    Saved,
    /// It still didn't land.
    Unsaved { reason: UnsavedReason },
    /// Nothing was pending: a later save of the list already landed it.
    NothingPending,
}

/// Typed `unsaved-lists-changed` event: [`unsaved_lists`] answers something new. Carries nothing on
/// purpose: the main window asks.
#[derive(Debug, Clone, Serialize, specta::Type, Event)]
#[tauri_specta(event_name = "unsaved-lists-changed")]
pub struct UnsavedListsChanged;

/// What a list meant to write, by list: the path and the whole JSON.
struct Pending {
    path: PathBuf,
    json: String,
    reason: UnsavedReason,
    /// What differs from the file on disk, or `None` when the file couldn't be compared.
    diff: Option<ListDiff>,
    serial: u32,
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static NEXT_SERIAL: AtomicU32 = AtomicU32::new(1);
/// Held across a write and its pending bookkeeping, so a retry can't land an older JSON over a
/// newer save that landed meanwhile.
static WRITES: Mutex<()> = Mutex::new(());
static PENDING: OnceLock<Mutex<HashMap<SavedList, Pending>>> = OnceLock::new();

fn pending() -> &'static Mutex<HashMap<SavedList, Pending>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Lets later changes nudge the windows. One before this is there when the main window first asks.
pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// Writes `value` to `path` as `list`, durably, through [`super::write_state_file`]. A write that
/// lands clears what was pending at that path. One that doesn't is logged, and stays pending with a
/// notice when it holds a change the person made. The answer is for a caller whose own logic
/// depends on the write; ❌ never show it to the person a second time.
pub fn save_list<T: PersonList>(path: &Path, list: SavedList, value: &T) -> Result<(), UnsavedReason> {
    let json = to_json(list, value)?;
    let _writes = WRITES.lock_ignore_poison();
    let Err(e) = super::write_state_file(path, &json) else {
        landed(path, list);
        return Ok(());
    };
    let reason = log_unwritten(list, &e);
    let wanted = value.person_entries();
    // A list whose file never loaded started empty, so everything in it is unsaved.
    let on_disk = match e {
        StateWriteError::NotLoaded => Some(Vec::new()),
        StateWriteError::Io(_) => entries_on_disk::<T>(path),
    };
    match on_disk.map(|on_disk| ListDiff::between::<T>(&on_disk, &wanted)) {
        // Nothing the person would miss, or they took the unsaved change back.
        Some(None) => landed(path, list),
        Some(Some(diff)) => keep_pending(path, list, json, reason, Some(diff)),
        None => keep_pending(path, list, json, reason, None),
    }
    Err(reason)
}

/// [`save_list`] for what Cmdr puts in a list by itself (the default favorites, the first presets):
/// a write that doesn't land is logged and raises no notice.
pub fn save_seeded_list<T: PersonList>(path: &Path, list: SavedList, value: &T) -> Result<(), UnsavedReason> {
    let json = to_json(list, value)?;
    let _writes = WRITES.lock_ignore_poison();
    super::write_state_file(path, &json).map_err(|e| log_unwritten(list, &e))?;
    landed(path, list);
    Ok(())
}

/// Writes `list`'s pending save again: the toast's "Try again".
pub fn retry(list: SavedList) -> SaveRetry {
    let _writes = WRITES.lock_ignore_poison();
    let Some((path, json)) = pending()
        .lock_ignore_poison()
        .get(&list)
        .map(|p| (p.path.clone(), p.json.clone()))
    else {
        return SaveRetry::NothingPending;
    };
    match super::write_state_file(&path, &json) {
        Ok(()) => {
            landed(&path, list);
            SaveRetry::Saved
        }
        Err(e) => {
            let reason = log_unwritten(list, &e);
            if let Some(pending) = pending().lock_ignore_poison().get_mut(&list) {
                pending.reason = reason;
            }
            SaveRetry::Unsaved { reason }
        }
    }
}

/// Every list with a change that isn't on disk, oldest first.
pub fn unsaved_lists() -> Vec<UnsavedList> {
    let mut lists: Vec<UnsavedList> = pending()
        .lock_ignore_poison()
        .iter()
        .map(|(list, pending)| UnsavedList {
            list: *list,
            reason: pending.reason,
            change: pending.diff.as_ref().map_or(UnsavedChange::Other, ListDiff::change),
            serial: pending.serial,
        })
        .collect();
    lists.sort_by_key(|unsaved| unsaved.serial);
    lists
}

/// The JSON meant for `path` that isn't there yet. ❗ A store that rereads its file on every call
/// reads this first: from the file alone, its next save would write the list without the change
/// and call it saved.
pub fn pending_json(path: &Path) -> Option<String> {
    pending()
        .lock_ignore_poison()
        .values()
        .find(|pending| pending.path == path)
        .map(|pending| pending.json.clone())
}

fn to_json<T: Serialize>(list: SavedList, value: &T) -> Result<String, UnsavedReason> {
    serde_json::to_string_pretty(value).map_err(|e| {
        // Our own store types always serialize, so this is a bug, not the disk.
        crate::log_error!(target: LOG_TARGET, "Couldn't serialize the {list:?} list: {e}");
        UnsavedReason::Other
    })
}

/// The list as it is on disk. `None` when the file can't be read or parsed, so there's nothing to
/// compare with.
fn entries_on_disk<T: PersonList>(path: &Path) -> Option<Vec<PersonEntry>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<T>(&bytes)
            .ok()
            .map(|landed| landed.person_entries()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Vec::new()),
        Err(_) => None,
    }
}

fn log_unwritten(list: SavedList, err: &StateWriteError) -> UnsavedReason {
    let reason = UnsavedReason::of(err);
    match err {
        StateWriteError::NotLoaded => {
            log::warn!(target: LOG_TARGET, "Didn't write the {list:?} list: it didn't load this session");
        }
        StateWriteError::Io(io) => {
            log::warn!(target: LOG_TARGET, "Couldn't write the {list:?} list: source=os, error_kind={:?}, code={:?}, reason={reason:?}, detail={:?}", io.kind(), io.raw_os_error(), cmdr_fs::log_detail::LogDetail(&io.to_string()));
        }
    }
    reason
}

/// Nothing of the person's is waiting for `path` any more, so its notice closes.
fn landed(path: &Path, list: SavedList) {
    let cleared = {
        let mut pending = pending().lock_ignore_poison();
        let ours = pending.get(&list).is_some_and(|p| p.path == path);
        ours && pending.remove(&list).is_some()
    };
    if cleared {
        nudge();
    }
}

fn keep_pending(path: &Path, list: SavedList, json: String, reason: UnsavedReason, diff: Option<ListDiff>) {
    {
        let mut pending = pending().lock_ignore_poison();
        let same = pending
            .get(&list)
            .filter(|p| p.path == path && p.diff == diff)
            .map(|p| p.serial);
        pending.insert(
            list,
            Pending {
                path: path.to_path_buf(),
                json,
                reason,
                diff,
                serial: same.unwrap_or_else(|| NEXT_SERIAL.fetch_add(1, Ordering::Relaxed)),
            },
        );
    }
    nudge();
}

fn nudge() {
    if let Some(app) = APP.get()
        && let Err(e) = UnsavedListsChanged.emit(app)
    {
        log::warn!(target: LOG_TARGET, "An unsaved-list notice didn't reach the windows: {e}");
    }
}

#[cfg(test)]
#[path = "unsaved_test.rs"]
mod unsaved_test;

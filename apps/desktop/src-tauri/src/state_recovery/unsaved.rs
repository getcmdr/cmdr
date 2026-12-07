//! A list the person built whose save didn't land, as they hear about it (#1502).
//!
//! Each list writes through [`save_list`]: the saved-server and trust lists by way of
//! `network::server_list_file::save`, favorites, and both preset stores. A write that doesn't
//! land (another program held the file past `durable_write_json`'s retry, a full disk, a file
//! this session couldn't read) keeps the JSON it meant to write as the list's pending save, and
//! queues one [`UnsavedList`] for the main window, which drains the queue through
//! `take_unsaved_lists` at start and on each [`UnsavedListQueued`] nudge, the same shape as the
//! recovery notice. The toast's "Try again" calls [`retry`], which writes the pending JSON again.
//! A later save of the same list that lands supersedes it: each save writes the whole list.
//!
//! ❗ The notice is the ONE place a failed list save reaches the person. The lists' mutators
//! (`remember`, `set_pinned`, `forget`, a preset's save, ...) don't hand it back up to their IPC
//! commands, so a dialog never reports the same failure a second time beside the toast.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_specta::Event;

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

/// One list whose latest save didn't land, as the person hears about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnsavedList {
    pub list: SavedList,
    pub reason: UnsavedReason,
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

/// Typed `unsaved-list-queued` event: an [`UnsavedList`] is waiting in the queue. Carries
/// nothing on purpose, like `StateRecoveryQueued`: the main window drains the queue.
#[derive(Debug, Clone, Serialize, specta::Type, Event)]
#[tauri_specta(event_name = "unsaved-list-queued")]
pub struct UnsavedListQueued;

/// What a list meant to write, by list: the path and the whole JSON.
struct Pending {
    path: PathBuf,
    json: String,
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static QUEUE: Mutex<Vec<UnsavedList>> = Mutex::new(Vec::new());
/// Held across a write and its pending bookkeeping, so a retry can't land an older JSON over a
/// newer save that landed meanwhile.
static WRITES: Mutex<()> = Mutex::new(());
static PENDING: OnceLock<Mutex<HashMap<SavedList, Pending>>> = OnceLock::new();

fn pending() -> &'static Mutex<HashMap<SavedList, Pending>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Lets later failures nudge the windows. One before this waits in the queue.
pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// Writes `value` to `path` as `list`, durably, through [`super::write_state_file`]. A write
/// that doesn't land is logged, kept as `list`'s pending save, and announced; one that lands
/// clears what was pending at that path. The answer is for a caller whose own logic depends on
/// the write; ❌ never show it to the person a second time.
pub fn save_list<T: Serialize>(path: &Path, list: SavedList, value: &T) -> Result<(), UnsavedReason> {
    let json = match serde_json::to_string_pretty(value) {
        Ok(json) => json,
        Err(e) => {
            // Our own store types always serialize, so this is a bug, not the disk.
            crate::log_error!(target: LOG_TARGET, "Couldn't serialize the {list:?} list: {e}");
            return Err(UnsavedReason::Other);
        }
    };
    let _writes = WRITES.lock_ignore_poison();
    let result = write_locked(path, list, json);
    if let Err(reason) = result {
        announce(UnsavedList { list, reason });
    }
    result
}

/// Writes `list`'s pending save again. The toast's "Try again"; a failure here isn't queued
/// again, since the caller is the toast that shows it.
pub fn retry(list: SavedList) -> SaveRetry {
    let _writes = WRITES.lock_ignore_poison();
    let Some((path, json)) = pending()
        .lock_ignore_poison()
        .get(&list)
        .map(|p| (p.path.clone(), p.json.clone()))
    else {
        return SaveRetry::NothingPending;
    };
    match write_locked(&path, list, json) {
        Ok(()) => SaveRetry::Saved,
        Err(reason) => SaveRetry::Unsaved { reason },
    }
}

/// Every list whose save didn't land since the last take, oldest first, one entry per list (the
/// latest reason). The main window's to call.
pub fn take_queued() -> Vec<UnsavedList> {
    std::mem::take(&mut *QUEUE.lock_ignore_poison())
}

fn write_locked(path: &Path, list: SavedList, json: String) -> Result<(), UnsavedReason> {
    match super::write_state_file(path, &json) {
        Ok(()) => {
            let mut pending = pending().lock_ignore_poison();
            if pending.get(&list).is_some_and(|p| p.path == path) {
                pending.remove(&list);
            }
            Ok(())
        }
        Err(e) => {
            let reason = UnsavedReason::of(&e);
            match &e {
                StateWriteError::NotLoaded => {
                    log::warn!(target: LOG_TARGET, "Didn't write the {list:?} list: it didn't load this session");
                }
                StateWriteError::Io(io) => {
                    log::warn!(target: LOG_TARGET, "Couldn't write the {list:?} list: source=os, error_kind={:?}, code={:?}, reason={reason:?}, detail={:?}", io.kind(), io.raw_os_error(), cmdr_fs::log_detail::LogDetail(&io.to_string()));
                }
            }
            pending().lock_ignore_poison().insert(
                list,
                Pending {
                    path: path.to_path_buf(),
                    json,
                },
            );
            Err(reason)
        }
    }
}

/// Queues `unsaved` (replacing an older entry for the same list) and nudges the windows.
fn announce(unsaved: UnsavedList) {
    {
        let mut queue = QUEUE.lock_ignore_poison();
        queue.retain(|queued| queued.list != unsaved.list);
        queue.push(unsaved);
    }
    if let Some(app) = APP.get()
        && let Err(e) = UnsavedListQueued.emit(app)
    {
        log::warn!(target: LOG_TARGET, "An unsaved-list notice didn't reach the windows: {e}");
    }
}

#[cfg(test)]
#[path = "unsaved_test.rs"]
mod unsaved_test;

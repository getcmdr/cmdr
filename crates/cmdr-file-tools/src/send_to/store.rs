//! The list's file: `send-to-apps.json` in the app data dir, `{ "version": 1, "apps": [...] }`.
//!
//! Read on first use (the first right-click that offers "Open with", or Settings), cached, and
//! every change is one locked step that writes temp+rename through the app's `state_files`: a
//! file that won't read is set aside and the person told once, never saved over. The shape and
//! the reasons are the open rules' (`open_rules/store.rs`), for a list a fifth the size.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::list::tidy_loaded;
use super::{SendToEntry, SendToRefusal};
use crate::state_files::{StateFiles, WriteRefusal};
use cmdr_fs::ignore_poison::IgnorePoison;

/// The list's file, in the data folder.
pub const FILENAME: &str = "send-to-apps.json";
const LOG_TARGET: &str = "send_to";

/// The file's format. A file with another version is set aside, like any that won't read.
const VERSION: u32 = 1;

/// On-disk shape. Generic over the list so a write can serialize a borrowed slice.
#[derive(Serialize, Deserialize)]
struct OnDisk<L> {
    version: u32,
    #[serde(default)]
    apps: L,
}

/// The remembered apps. Pointed at their file at startup (`attach_at`), read on first use.
pub static SEND_TO: SendToStore = SendToStore::new();

/// What an edit did: the list after, its revision, and whether it changed (and so was written).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    /// The list after the edit.
    pub apps: Vec<SendToEntry>,
    /// Its revision, which moves on with each change.
    pub revision: u32,
    /// Whether the edit changed anything.
    pub changed: bool,
}

/// Declared once as [`SEND_TO`]; tests make their own.
pub struct SendToStore {
    inner: Mutex<Inner>,
}

struct Inner {
    /// The file, and how it's read and written. `None` before startup attached it (and in tests that
    /// don't): the list then lives in memory only, starting empty.
    file: Option<(PathBuf, StateFiles)>,
    /// `None` until the first read.
    apps: Option<Vec<SendToEntry>>,
    /// Bumped by every edit that changes the list (`SendToList::revision`).
    revision: u32,
}

impl Inner {
    fn loaded(&mut self) -> &mut Vec<SendToEntry> {
        let file = self.file.as_ref();
        self.apps
            .get_or_insert_with(|| file.map(|(path, files)| read(path, *files)).unwrap_or_default())
    }
}

impl Default for SendToStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SendToStore {
    /// A store with no file yet: empty, and in memory only.
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                file: None,
                apps: None,
                revision: 0,
            }),
        }
    }

    /// Points the store at its file, and at how the app reads and writes it. The next use reads it.
    pub fn attach_at(&self, file: PathBuf, files: StateFiles) {
        let mut inner = self.inner.lock_ignore_poison();
        inner.file = Some((file, files));
        inner.apps = None;
    }

    /// Every entry, most recently used first, and the revision they are, read together.
    pub fn snapshot(&self) -> (u32, Vec<SendToEntry>) {
        let mut inner = self.inner.lock_ignore_poison();
        let apps = inner.loaded().clone();
        (inner.revision, apps)
    }

    /// Runs `change` on the list as ONE locked step. A refusal changes nothing; a change that
    /// leaves the list as it was writes nothing.
    pub fn edit(
        &self,
        op: &str,
        change: impl FnOnce(&mut Vec<SendToEntry>) -> Result<(), SendToRefusal>,
    ) -> Result<Edited, SendToRefusal> {
        let mut inner = self.inner.lock_ignore_poison();
        let mut next = inner.loaded().clone();
        change(&mut next)?;
        let changed = next != *inner.loaded();
        if changed {
            if let Some((file, files)) = inner.file.as_ref()
                && let Err(e) = write(file, *files, &next)
            {
                log::warn!(target: LOG_TARGET, "Couldn't write the Send to apps after {op}: {e}");
            }
            inner.apps = Some(next.clone());
            inner.revision = inner.revision.wrapping_add(1);
        }
        Ok(Edited {
            apps: next,
            revision: inner.revision,
            changed,
        })
    }
}

/// Reads the list at `file`. No file is no apps. One that won't read or parse, or carries another
/// version, is set aside and the list starts empty. An entry list out of shape (a hand edit) is
/// tidied here, with a log line.
fn read(file: &Path, files: StateFiles) -> Vec<SendToEntry> {
    // A killed write's leftover, so it can't shadow a later one.
    let leftover = file.with_extension("json.tmp");
    if leftover.exists() {
        let _ = std::fs::remove_file(&leftover);
    }
    let parsed = files.load(file, |bytes| {
        let on_disk: OnDisk<Vec<SendToEntry>> = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if on_disk.version != VERSION {
            return Err(format!("version {}, expected {VERSION}", on_disk.version));
        }
        Ok(on_disk.apps)
    });
    let Some(apps) = parsed else {
        return Vec::new();
    };
    let (apps, dropped) = tidy_loaded(apps);
    if dropped > 0 {
        log::warn!(target: LOG_TARGET, "Dropped {dropped} Send to entries that repeated an app or ran past the list's length");
    }
    apps
}

fn write(file: &Path, files: StateFiles, apps: &[SendToEntry]) -> Result<(), WriteRefusal> {
    let on_disk = OnDisk { version: VERSION, apps };
    let json = serde_json::to_string_pretty(&on_disk).map_err(std::io::Error::other)?;
    (files.write)(file, &json)
}

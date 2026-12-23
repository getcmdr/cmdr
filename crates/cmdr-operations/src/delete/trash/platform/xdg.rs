//! The freedesktop.org trash layout, which the `trash` crate writes but never reports back:
//! where a trashed item lands, and the `.trashinfo` record beside it. Linux's arm asks it to
//! find an item's in-trash location (`linux.rs`); compiled for tests everywhere, since it's
//! plain file layout (`DETAILS.md` § "Linux: the XDG trash").
//!
//! A trash folder holds `files/<slot>` (the item) and `info/<slot>.trashinfo` (its original
//! path and date). The crate's `<slot>` is the item's name on its first try, then
//! `<name>.2`, `<name>.3`, …: the first try whose `.trashinfo` AND `files/` entry are both
//! free (`trash` 5.4 `freedesktop.rs::move_to_trash`).

use cmdr_fs::disk as fs;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// How far [`next_free_slot`] looks before giving up: past this many same-named items in one
/// trash folder, the location goes unrecorded (an honest "can't roll back").
const MAX_TRIES: usize = 10_000;

/// One `files/` + `info/` pair a trash move can claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Slot {
    /// `<trash>/files/<slot>`: where the item lands.
    pub(super) item: PathBuf,
    /// `<trash>/info/<slot>.trashinfo`: its record.
    pub(super) info: PathBuf,
}

/// The crate's name for its `attempt`-th try (1-based): `name`, then `name.2`, `name.3`, ….
fn slot_name(name: &OsStr, attempt: usize) -> OsString {
    let mut slot = name.to_owned();
    if attempt > 1 {
        slot.push(format!(".{attempt}"));
    }
    slot
}

fn slot_at(trash: &Path, name: &OsStr, attempt: usize) -> Slot {
    let slot = slot_name(name, attempt);
    let mut info_name = slot.clone();
    info_name.push(".trashinfo");
    Slot {
        item: trash.join("files").join(&slot),    // allowed-std-join: a local trash folder
        info: trash.join("info").join(info_name), // allowed-std-join: a local trash folder
    }
}

/// Whether anything (a dangling link included) sits at `path`.
fn taken(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Where a trash move into `trash` would put an item named `name` right now: the first try
/// whose record and entry are both free. A `trash` folder that doesn't exist yet answers the
/// first try. `None` past [`MAX_TRIES`].
pub(super) fn next_free_slot(trash: &Path, name: &OsStr) -> Option<Slot> {
    (1..=MAX_TRIES)
        .map(|attempt| slot_at(trash, name, attempt))
        .find(|slot| !taken(&slot.info) && !taken(&slot.item))
}

/// Whether `slot` (free before the move) now holds the item trashed from `original`: its
/// record names `original`, and its entry is there.
pub(super) fn holds(slot: &Slot, original: &Path) -> bool {
    taken(&slot.item)
        && fs::read(&slot.info)
            .ok()
            .and_then(|record| recorded_path(&record))
            .is_some_and(|path| path == original)
}

/// The `Path=` a `.trashinfo` record holds, percent-decoded. `None` for anything that isn't
/// a `[Trash Info]` record with one.
fn recorded_path(record: &[u8]) -> Option<PathBuf> {
    let mut lines = record
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    if lines.next()? != b"[Trash Info]" {
        return None;
    }
    let encoded = lines.find_map(|line| line.strip_prefix(b"Path="))?;
    Some(PathBuf::from(OsString::from_vec(percent_decode(encoded)?)))
}

/// `%XX` escapes to their bytes; `None` for a broken escape.
fn percent_decode(encoded: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(encoded.len());
    let mut bytes = encoded.iter();
    while let Some(&b) = bytes.next() {
        if b == b'%' {
            let hi = (*bytes.next()? as char).to_digit(16)?;
            let lo = (*bytes.next()? as char).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
        } else {
            out.push(b);
        }
    }
    Some(out)
}

/// The `.trashinfo` record of the item at `in_trash`, when `in_trash` is an entry in a trash
/// folder's `files/` and the record beside it really is one. A restore that took the item
/// back out deletes it, or the desktop's trash would list an item that's gone. Shape-checked
/// hard, since the rollback runner calls the tidy-up after every same-volume restore rename,
/// including a plain move's: only a folder named like a trash (`Trash`, `.Trash-<uid>`, or
/// `.Trash/<uid>`) holding a `files/` and a `[Trash Info]` record counts.
pub(super) fn record_of(in_trash: &Path) -> Option<PathBuf> {
    let files = in_trash.parent()?;
    if files.file_name()? != "files" {
        return None;
    }
    let trash = files.parent()?;
    if !looks_like_a_trash(trash) {
        return None;
    }
    let mut info_name = in_trash.file_name()?.to_owned();
    info_name.push(".trashinfo");
    let info = trash.join("info").join(info_name); // allowed-std-join: a local trash folder
    let record = fs::read(&info).ok()?;
    record.starts_with(b"[Trash Info]").then_some(info)
}

fn is_uid(name: &OsStr) -> bool {
    !name.is_empty() && name.as_bytes().iter().all(u8::is_ascii_digit)
}

fn looks_like_a_trash(trash: &Path) -> bool {
    let Some(name) = trash.file_name() else {
        return false;
    };
    if name == "Trash" {
        return true;
    }
    if let Some(uid) = name.as_bytes().strip_prefix(b".Trash-") {
        return is_uid(OsStr::from_bytes(uid));
    }
    is_uid(name) && trash.parent().and_then(Path::file_name) == Some(OsStr::new(".Trash"))
}

#[cfg(test)]
#[path = "xdg_tests.rs"]
mod tests;

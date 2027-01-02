//! What a drag of virtual items (a phone, a server Cmdr reaches itself, the inside of an
//! archive) offers another app on Windows, with no COM in it: the flat list of entries the
//! Shell's file descriptors carry (`walk.rs`), the reader each entry's contents stream from
//! (`reader.rs`), and the per-item outcome the failure toast reads (here). The COM shell around
//! it is `../windows/virtual_files/`. Plain Rust over `Volume`, so every rule is tested on each
//! OS, not only on the Windows lane.

mod reader;
#[cfg(test)]
mod tests;
mod walk;

pub(super) use reader::OfferReader;
pub(super) use walk::plan_offer;

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use crate::file_system::volume::{Volume, VolumeError};

/// Finds the volume that serves a dragged path, routes included (inside a `.zip` or a repo's
/// `.git` trees), or `None` when it's gone since the drag started.
pub(super) type Resolve = dyn Fn(&AppPath) -> Option<Arc<dyn Volume>> + Send + Sync;

/// The most UTF-16 units a descriptor's path may hold: `FILEDESCRIPTORW.cFileName` is
/// `MAX_PATH` (260) units, its terminating NUL included.
pub(super) const DESCRIPTOR_PATH_UNITS: usize = 260;

/// One entry the drop target is offered: a dragged item, or something inside a dragged folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OfferedEntry {
    /// Its path under the folder it's dropped in, names joined by `\` (what Explorer reads to
    /// rebuild the tree), as UTF-16 with no NUL. Always fits [`DESCRIPTOR_PATH_UNITS`].
    pub(super) relative: Vec<u16>,
    pub(super) is_dir: bool,
    /// Bytes, when the listing knew. Explorer sizes its progress bar by it.
    pub(super) size: Option<u64>,
    /// Last modified, Unix seconds, when the listing knew.
    pub(super) modified_unix: Option<u64>,
    /// Where its bytes come from.
    pub(super) source: AppPathBuf,
    /// The dragged item it belongs to (index into the session's items).
    pub(super) item: usize,
}

/// Everything one drag offers: the entries, parents before children, and the dragged items left
/// out whole (their tree couldn't be read, or holds a name or path a descriptor can't carry).
// DEFAULT-OK: an empty offer is what a drag of nothing plans.
#[derive(Debug, Default)]
pub(super) struct OfferPlan {
    pub(super) entries: Vec<OfferedEntry>,
    pub(super) left_out: Vec<usize>,
    /// The names of links inside a dragged archive folder: a descriptor carries files and
    /// folders only, so they stay out and the toast names them.
    pub(super) links_left_out: Vec<String>,
}

/// `parent` and `name` joined as a descriptor path, or `None` when `name` isn't one name (empty,
/// `.`, `..`, or holding `\`, `/`, or NUL: a server's `a\b` would land as a folder `a` holding
/// `b`) or the joined path doesn't fit [`DESCRIPTOR_PATH_UNITS`].
pub(super) fn descriptor_path(parent: &[u16], name: &[u16]) -> Option<Vec<u16>> {
    const BACKSLASH: u16 = b'\\' as u16;
    let dot = u16::from(b'.');
    let is_dots = name == [dot] || name == [dot, dot];
    let bad_unit = name
        .iter()
        .any(|&unit| unit == BACKSLASH || unit == u16::from(b'/') || unit == 0);
    if name.is_empty() || is_dots || bad_unit {
        return None;
    }
    let mut joined = Vec::with_capacity(parent.len() + 1 + name.len());
    joined.extend_from_slice(parent);
    if !parent.is_empty() {
        joined.push(BACKSLASH);
    }
    joined.extend_from_slice(name);
    (joined.len() < DESCRIPTOR_PATH_UNITS).then_some(joined)
}

/// The bytes of one `FILEDESCRIPTORW` (`#pragma pack(1)`, 592 bytes): flags, a zero CLSID, size,
/// and point, the attributes, three `FILETIME`s (only the write time set), the size high word
/// FIRST, then the NUL-padded name.
pub(super) const DESCRIPTOR_BYTES: usize = 4 + 16 + 8 + 8 + 4 + 3 * 8 + 4 + 4 + DESCRIPTOR_PATH_UNITS * 2;

/// A `FILEGROUPDESCRIPTORW` for `entries`, byte for byte as the `CFSTR_FILEDESCRIPTORW` block
/// carries it: the count, then one descriptor per entry, in order. Every descriptor asks for
/// Explorer's progress UI (`FD_PROGRESSUI`) and carries attributes (folder or file), plus the size
/// and write time where known. Little-endian, which every Windows target is.
pub(super) fn file_group_descriptor(entries: &[OfferedEntry]) -> Vec<u8> {
    const FD_ATTRIBUTES: u32 = 0x4;
    const FD_WRITESTIME: u32 = 0x20;
    const FD_FILESIZE: u32 = 0x40;
    const FD_PROGRESSUI: u32 = 0x4000;
    const FD_UNICODE: u32 = 0x8000_0000;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

    let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
    let mut bytes = Vec::with_capacity(4 + entries.len() * DESCRIPTOR_BYTES);
    bytes.extend_from_slice(&count.to_le_bytes());
    for entry in entries {
        let mut flags = FD_ATTRIBUTES | FD_PROGRESSUI | FD_UNICODE;
        let size = entry.size.filter(|_| !entry.is_dir);
        if size.is_some() {
            flags |= FD_FILESIZE;
        }
        if entry.modified_unix.is_some() {
            flags |= FD_WRITESTIME;
        }
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&[0; 16 + 8 + 8]); // clsid, sizel, pointl
        let attributes = if entry.is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_NORMAL
        };
        bytes.extend_from_slice(&attributes.to_le_bytes());
        bytes.extend_from_slice(&[0; 8 + 8]); // creation and access times
        bytes.extend_from_slice(&entry.modified_unix.map_or(0, filetime_ticks).to_le_bytes());
        let size = size.unwrap_or(0);
        bytes.extend_from_slice(&((size >> 32) as u32).to_le_bytes());
        bytes.extend_from_slice(&((size & 0xFFFF_FFFF) as u32).to_le_bytes());
        for index in 0..DESCRIPTOR_PATH_UNITS {
            let unit = entry.relative.get(index).copied().unwrap_or(0);
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes
}

/// Unix seconds as a `FILETIME`'s 100-nanosecond ticks since 1601-01-01 (UTC).
pub(super) fn filetime_ticks(unix_seconds: u64) -> u64 {
    const SECONDS_FROM_1601_TO_1970: u64 = 11_644_473_600;
    const TICKS_PER_SECOND: u64 = 10_000_000;
    unix_seconds
        .saturating_add(SECONDS_FROM_1601_TO_1970)
        .saturating_mul(TICKS_PER_SECOND)
}

/// The Win32 error code a failed read hands Explorer, so its own error dialog names the cause
/// ("The device is not connected.") rather than a bare failure. Typed by variant, ❌ never by
/// message.
pub(super) fn win32_code_for(error: &VolumeError) -> u32 {
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_READ_FAULT: u32 = 30;
    const ERROR_SEM_TIMEOUT: u32 = 121;
    const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
    const ERROR_CANCELLED: u32 = 1223;
    match error {
        VolumeError::NotFound(_) => ERROR_FILE_NOT_FOUND,
        VolumeError::PermissionDenied { .. } => ERROR_ACCESS_DENIED,
        VolumeError::DeviceDisconnected(_) | VolumeError::NotConnected(_) | VolumeError::DeviceSessionReset(_) => {
            ERROR_DEVICE_NOT_CONNECTED
        }
        VolumeError::ConnectionTimeout(_) | VolumeError::AnswerCutOff(_) | VolumeError::PauseOutlasted(_) => {
            ERROR_SEM_TIMEOUT
        }
        VolumeError::Cancelled(_) => ERROR_CANCELLED,
        _ => ERROR_READ_FAULT,
    }
}

/// How one dragged item fared, for the failure toast.
#[derive(Debug, Clone)]
struct ItemOutcome {
    /// Its name as a person reads it.
    leaf: String,
    is_dir: bool,
    /// Its files' entry indexes not yet read to their end.
    unread: Vec<usize>,
    failed: bool,
}

/// What one drag's drop came to, per dragged item: which were read whole, which failed.
#[derive(Debug, Clone)]
pub(super) struct OfferOutcomes {
    items: Vec<ItemOutcome>,
    /// The links the offer left out ([`OfferPlan::links_left_out`]).
    links_left_out: Vec<String>,
}

/// The failure toast's counts (`drag-out-session-complete`): top-level items, as macOS counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OfferSummary {
    pub(super) files_succeeded: usize,
    pub(super) folders_succeeded: usize,
    pub(super) failures: Vec<String>,
}

impl OfferOutcomes {
    /// Nothing known yet about the items named `leaves`, in drag order.
    pub(super) fn new(leaves: Vec<String>) -> Self {
        let items = leaves
            .into_iter()
            .map(|leaf| ItemOutcome {
                leaf,
                is_dir: false,
                unread: Vec::new(),
                failed: false,
            })
            .collect();
        Self {
            items,
            links_left_out: Vec::new(),
        }
    }

    /// Takes in the plan: each item's kind and files, and the items it left out (failed).
    pub(super) fn planned(&mut self, plan: &OfferPlan) {
        for (index, entry) in plan.entries.iter().enumerate() {
            let Some(item) = self.items.get_mut(entry.item) else {
                continue;
            };
            if entry.is_dir {
                item.is_dir = true;
            } else {
                item.unread.push(index);
            }
        }
        for &left_out in &plan.left_out {
            if let Some(item) = self.items.get_mut(left_out) {
                item.failed = true;
            }
        }
        self.links_left_out.extend(plan.links_left_out.iter().cloned());
    }

    /// The file at `entry` (of `item`) was read to its end.
    pub(super) fn read_whole(&mut self, item: usize, entry: usize) {
        if let Some(item) = self.items.get_mut(item) {
            item.unread.retain(|&unread| unread != entry);
        }
    }

    /// A read of `item` failed.
    pub(super) fn failed(&mut self, item: usize) {
        if let Some(item) = self.items.get_mut(item) {
            item.failed = true;
        }
    }

    /// The toast's counts, or `None` when nothing failed: Explorer shows the drop's progress and
    /// result itself, so Cmdr speaks only when it knows something went wrong. A succeeded item
    /// is one read whole; one the drop target never read (a cancel) counts neither way.
    pub(super) fn summary(&self) -> Option<OfferSummary> {
        let failures: Vec<String> = self
            .items
            .iter()
            .filter(|item| item.failed)
            .map(|item| item.leaf.clone())
            .chain(self.links_left_out.iter().cloned())
            .collect();
        if failures.is_empty() {
            return None;
        }
        let whole = || self.items.iter().filter(|item| !item.failed && item.unread.is_empty());
        Some(OfferSummary {
            files_succeeded: whole().filter(|item| !item.is_dir).count(),
            folders_succeeded: whole().filter(|item| item.is_dir).count(),
            failures,
        })
    }
}

//! A local item's xattrs on their way into an archive, and the question a delete asks once
//! they're there: does the archive hold everything this item wears? Both read through
//! `cmdr_fs::metadata`'s strict readers, ❌ never the `xattr` crate, which cuts a fork short.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::Path;

use cmdr_fs::metadata::{self, Xattr, XattrValue};
use cmdr_fs::os_junk_files::RUNNING_ON_MACOS;

use crate::apple_double::{self, AttributesPrint, FINDER_INFO_XATTR, MAX_SIDECAR_BYTES, would_be_missed};

/// The AppleDouble sidecar for the open local file `file`, or `None` when it
/// carries no xattr worth keeping (David's call: an ordinary zip stays free of
/// `__MACOSX` for Windows users). Provenance and quarantine alone aren't, and
/// neither is an all-zero FinderInfo; they cost one name-only `flistxattr`.
/// macOS only: `__MACOSX` is a Mac convention, and Linux's `user.*` xattrs
/// would mean nothing to a Mac reading it.
pub fn local_file_sidecar(file: &File) -> Option<Vec<u8>> {
    if !RUNNING_ON_MACOS {
        return None;
    }
    let names = metadata::xattr_names_of(file).ok()?;
    apple_double::sidecar_for(names, |name| {
        sidecar_value(name, metadata::read_xattr_of(file, name, MAX_SIDECAR_BYTES))
    })
}

/// [`local_file_sidecar`] for the local folder at `path`, read without following
/// a link.
pub fn local_folder_sidecar(path: &Path) -> Option<Vec<u8>> {
    if !RUNNING_ON_MACOS {
        return None;
    }
    let names = metadata::xattr_names_at(path).ok()?;
    apple_double::sidecar_for(names, |name| {
        sidecar_value(name, metadata::read_xattr_at(path, name, MAX_SIDECAR_BYTES))
    })
}

/// A value for a sidecar. One that's too long or can't be read is left out and logged:
/// [`sidecar_holds`] then says so.
fn sidecar_value(name: &OsStr, read: io::Result<XattrValue>) -> Option<Vec<u8>> {
    match read {
        Ok(XattrValue::Whole(value)) => Some(value),
        Ok(XattrValue::Gone) => None,
        Ok(XattrValue::Longer(len)) => {
            // allowed-log-private: an xattr key (`com.apple.…`), the triage clue, not a file's name
            log::warn!(target: "archive", "Left the {len}-byte xattr {name:?} out of a sidecar: past its cap");
            None
        }
        Err(e) => {
            // allowed-log-private: an xattr key (`com.apple.…`), the triage clue, not a file's name
            log::warn!(target: "archive", "Left the xattr {name:?} out of a sidecar, it didn't read: {e}");
            None
        }
    }
}

/// What the sidecar `bytes` gives back to whoever extracts it: read back, ❌ never taken from
/// what went in. `None` for one no reader here takes (past the cap) or that holds nothing
/// anybody would miss.
pub fn sidecar_holds(bytes: &[u8]) -> Option<AttributesPrint> {
    if bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return None;
    }
    AttributesPrint::of(&apple_double::parse(bytes))
}

/// Whether everything a person would miss among the xattrs of the local item at `path` is in the
/// archive, which holds `held` of it. `false` for any doubt: the item is about to be deleted
/// for good. One `listxattr` for an item with nothing of the kind. Blocking.
pub fn archive_holds_xattrs_at(path: &Path, held: Option<&AttributesPrint>) -> bool {
    let Ok(names) = metadata::xattr_names_at(path) else {
        return false;
    };
    let mut xattrs = Vec::new();
    let mut room = MAX_SIDECAR_BYTES;
    for name in names {
        let text = name.to_string_lossy();
        if !may_be_missed(&text) {
            continue;
        }
        // Nothing holds it, so only a value that says nothing could still let the item go.
        if held.is_none() && text != FINDER_INFO_XATTR {
            return false;
        }
        match metadata::read_xattr_at(path, &name, room) {
            Ok(XattrValue::Whole(value)) => {
                room -= value.len() as u64;
                xattrs.push(Xattr { name, value });
            }
            Ok(XattrValue::Gone) => {}
            Ok(XattrValue::Longer(_)) | Err(_) => return false,
        }
    }
    archive_holds_xattrs(&xattrs, held)
}

/// [`archive_holds_xattrs_at`] for an item whose xattrs are read already: `xattrs` is all of them
/// that [`may_be_missed`], each with its whole value.
pub fn archive_holds_xattrs(xattrs: &[Xattr], held: Option<&AttributesPrint>) -> bool {
    AttributesPrint::of(xattrs).is_none_or(|now| held == Some(&now))
}

/// Whether somebody could miss an xattr named `name`, depending on its value.
pub fn may_be_missed(name: &str) -> bool {
    name == apple_double::RESOURCE_FORK_XATTR || would_be_missed(name, &[1])
}

/// Whether the AppleDouble file `bytes` holds something a person would miss. `true` for bytes that
/// aren't one, since nothing says what they are.
pub fn apple_double_would_be_missed(bytes: &[u8]) -> bool {
    apple_double::parse_known(bytes).is_none_or(|xattrs| AttributesPrint::of(&xattrs).is_some())
}

//! macOS names the mount's source and type, so the one rule for a local disk decides.

use std::ffi::{CStr, CString, c_char};
use std::io;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

use super::unix::statfs;
use crate::filesystem_kind::mount_is_local_disk;
use crate::os_error::OsErrorClass;

pub(crate) fn may_hide_links(folder: &Path) -> bool {
    let Some(stat) = statfs(folder) else { return true };
    let (source, fs_type) = (text(&stat.f_mntfromname), text(&stat.f_fstypename));
    !mount_is_local_disk(source.as_deref(), fs_type.as_deref())
}

/// An attribute nobody sets. Samba drops the name of a stream behind a link, so asking a link for
/// it answers with the target's own content.
const NOBODY_SETS_THIS: &CStr = c"com.getcmdr.link-probe";

/// ❗ Asked with room for a few bytes, ❌ never for the length alone: that reads the list of streams,
/// which gives nothing away. `smbfs` reads no more than there's room for.
///
/// ❗ The mount is asked of `path`'s folder, ❌ never of `path`: `statfs` follows a link, so taking away
/// one on this disk that leads to a share would wait for that share, for minutes once it's gone.
pub(crate) fn asks_for_a_link(path: &Path) -> io::Result<bool> {
    let Some(stat) = path.parent().and_then(statfs).filter(is_smbfs) else {
        return Ok(false);
    };
    let answer = probe(path);
    if !answers_as_a_link(path, &answer) {
        return match answer.err().flatten() {
            Some(code) if OsErrorClass::of_code(code).is_transport() => Err(io::Error::from_raw_os_error(code)),
            _ => Ok(false),
        };
    }
    // A server that answers any name this way says nothing about this one, and then it does so for
    // the top of the share too. ❗ Only that answer clears `path`: a top nobody may read, or one
    // that didn't answer, says nothing, and `path` did.
    let top: Vec<u8> = stat.f_mntonname.iter().map(|c| c.to_ne_bytes()[0]).collect();
    let top = top.split(|byte| *byte == 0).next().unwrap_or_default().to_vec();
    Ok(match probe(&PathBuf::from(std::ffi::OsString::from_vec(top))) {
        Ok(_) | Err(Some(libc::ERANGE)) => false,
        top => top != answer,
    })
}

/// Whether `folder` is on `smbfs`, the one mount that gives links away.
pub(crate) fn may_give_links_away(folder: &Path) -> bool {
    statfs(folder).as_ref().is_some_and(is_smbfs)
}

fn is_smbfs(stat: &libc::statfs) -> bool {
    text(&stat.f_fstypename).as_deref() == Some("smbfs")
}

/// The target's content for a link to a file, however short, "too long" for one that doesn't fit, and
/// `EINVAL` for a link to a folder. Anything that is no link has no such attribute.
fn answers_as_a_link(path: &Path, answer: &Result<usize, Option<i32>>) -> bool {
    match answer {
        Ok(_) | Err(Some(libc::ERANGE)) => true,
        Err(Some(libc::EINVAL)) => std::fs::symlink_metadata(path).is_ok_and(|stat| stat.is_dir()),
        Err(_) => false,
    }
}

/// How many bytes the attribute has, or the OS's error number.
fn probe(path: &Path) -> Result<usize, Option<i32>> {
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| None)?;
    let mut room = [0_u8; 16];
    // SAFETY: both names are NUL-terminated and outlive the call, and `room` is writable for the
    // length passed with it.
    let length = unsafe {
        libc::getxattr(
            path.as_ptr(),
            NOBODY_SETS_THIS.as_ptr(),
            room.as_mut_ptr().cast(),
            room.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    usize::try_from(length).map_err(|_| io::Error::last_os_error().raw_os_error())
}

/// A field `statfs` fills, up to its NUL.
fn text(field: &[c_char]) -> Option<String> {
    let bytes: Vec<u8> = field.iter().map(|c| c.to_ne_bytes()[0]).collect();
    let text = CStr::from_bytes_until_nul(&bytes).ok()?;
    Some(text.to_string_lossy().into_owned())
}

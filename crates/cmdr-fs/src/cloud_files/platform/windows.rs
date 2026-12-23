//! Windows: the item's own find data (`FindFirstFileExW` with basic info), which reads the
//! folder's record of the item and opens nothing, so no placeholder hydrates. For a reparse
//! point, `dwReserved0` holds its tag.

use std::io;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, WIN32_FIND_DATAW,
};

use super::super::{BytesPlace, PlaceholderState, placeholder_state};

/// How many links [`place_of`] follows before it gives up on a loop.
const MAX_LINKS: u32 = 16;

pub(crate) fn placeholder_state_at(path: &Path) -> Option<PlaceholderState> {
    let path = crate::disk::openable(path).ok()?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `WIN32_FIND_DATAW` is plain old data (integers and fixed arrays), so all-zero is
    // a valid value for the call to overwrite.
    let mut found: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    // SAFETY: `wide` is NUL-terminated, `found` is the `WIN32_FIND_DATAW` that
    // `FindExInfoBasic` fills, and the filter and flags are the documented "none" values.
    let handle = unsafe {
        FindFirstFileExW(
            wide.as_ptr(),
            FindExInfoBasic,
            (&raw mut found).cast(),
            FindExSearchNameMatch,
            std::ptr::null(),
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: `handle` is the live search handle `FindFirstFileExW` just returned.
    unsafe { FindClose(handle) };
    Some(placeholder_state(found.dwFileAttributes, found.dwReserved0))
}

pub(crate) fn is_online_only_at(path: &Path) -> bool {
    placeholder_state_at(path) == Some(PlaceholderState::OnlineOnly)
}

pub(crate) fn provider_name(_home: &Path, _path: &Path) -> Option<String> {
    None
}

/// Follows a link by its text, one folder record at a time, so asking opens no placeholder.
pub(crate) fn place_of(path: &Path) -> BytesPlace {
    let mut at = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        match placeholder_state_at(&at) {
            None => return BytesPlace::Unknown,
            Some(PlaceholderState::OnlineOnly) => return BytesPlace::OnlineOnly,
            Some(PlaceholderState::LocallyAvailable | PlaceholderState::AlwaysKept) => return BytesPlace::OnDevice,
            Some(PlaceholderState::NotCloud) => {}
        }
        let Ok(meta) = crate::disk::symlink_metadata(&at) else {
            return BytesPlace::Unknown;
        };
        if !meta.is_symlink() {
            return BytesPlace::OnDevice;
        }
        let (Ok(target), Some(folder)) = (crate::disk::read_link(&at), at.parent()) else {
            return BytesPlace::Unknown;
        };
        // An absolute target replaces the folder, as `join` does.
        at = folder.join(target);
    }
    BytesPlace::Unknown
}

/// This OS has no switch, so nothing to put back.
pub(crate) struct NoDownloads(PhantomData<*const ()>);

impl NoDownloads {
    pub(crate) fn on_this_thread() -> io::Result<Self> {
        Ok(Self(PhantomData))
    }
}

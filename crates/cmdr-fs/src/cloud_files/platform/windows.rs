//! Windows: the item's own find data (`FindFirstFileExW` with basic info), which reads the
//! folder's record of the item and opens nothing, so no placeholder hydrates. For a reparse
//! point, `dwReserved0` holds its tag.

use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, WIN32_FIND_DATAW,
};

use super::super::{PlaceholderState, placeholder_state};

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

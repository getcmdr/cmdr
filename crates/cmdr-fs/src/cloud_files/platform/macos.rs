//! macOS has no Cloud Files placeholders; a File Provider (iCloud Drive, OneDrive, Dropbox, Box,
//! Google Drive) marks a file whose bytes live only in the cloud `SF_DATALESS` instead, read off
//! `symlink_metadata` so asking never downloads it.

use std::io;
use std::marker::PhantomData;
use std::os::macos::fs::MetadataExt as _;
use std::path::Path;

use super::super::{BytesPlace, PlaceholderState};

/// `SF_DATALESS` from `<sys/stat.h>` (`libc` doesn't export it).
const SF_DATALESS: u32 = 0x4000_0000;

/// `IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES`, `IOPOL_SCOPE_THREAD`, and
/// `IOPOL_MATERIALIZE_DATALESS_FILES_OFF` from `<sys/resource.h>` (`libc` exports none of them).
const MATERIALIZE_DATALESS_FILES: libc::c_int = 3;
const THIS_THREAD: libc::c_int = 1;
pub(crate) const DOWNLOADS_OFF: libc::c_int = 1;

unsafe extern "C" {
    fn getiopolicy_np(iotype: libc::c_int, scope: libc::c_int) -> libc::c_int;
    fn setiopolicy_np(iotype: libc::c_int, scope: libc::c_int, policy: libc::c_int) -> libc::c_int;
}

pub(crate) fn placeholder_state_at(_path: &Path) -> Option<PlaceholderState> {
    None
}

pub(crate) fn is_online_only_at(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.st_flags() & SF_DATALESS != 0)
}

pub(crate) fn provider_name(home: &Path, path: &Path) -> Option<String> {
    crate::cloud_provider::locate(home, path).map(|found| found.drive.provider.display_name().to_string())
}

/// Asked with downloads off, because the file's folder can be a stub itself, and looking a name up
/// in one downloads its listing. That lookup answers `EDEADLK`, and nothing in such a folder is here.
pub(crate) fn place_of(path: &Path) -> BytesPlace {
    let Ok(_no_downloads) = NoDownloads::on_this_thread() else {
        return BytesPlace::Unknown;
    };
    match crate::disk::metadata(path) {
        Ok(meta) if meta.st_flags() & SF_DATALESS != 0 => BytesPlace::OnlineOnly,
        Ok(_) => BytesPlace::OnDevice,
        Err(error) if error.raw_os_error() == Some(libc::EDEADLK) => BytesPlace::OnlineOnly,
        Err(_) => BytesPlace::Unknown,
    }
}

/// This thread's policy for reading a stub: whether the read downloads it. `-1` when macOS won't say.
pub(crate) fn downloads_policy() -> libc::c_int {
    // SAFETY: takes two plain integers and touches only the calling thread's own policy.
    unsafe { getiopolicy_np(MATERIALIZE_DATALESS_FILES, THIS_THREAD) }
}

/// Turns downloading a stub off for this thread (Apple's TN3150: "Getting ready for dataless
/// files"), so a read of one answers `EDEADLK`. Holds the policy to put back.
pub(crate) struct NoDownloads {
    before: libc::c_int,
    /// The policy is this thread's, so its guard stays here.
    _this_thread: PhantomData<*const ()>,
}

impl NoDownloads {
    pub(crate) fn on_this_thread() -> io::Result<Self> {
        let before = downloads_policy();
        if before < 0 {
            return Err(io::Error::last_os_error());
        }
        set_downloads_policy(DOWNLOADS_OFF)?;
        Ok(Self {
            before,
            _this_thread: PhantomData,
        })
    }
}

impl Drop for NoDownloads {
    fn drop(&mut self) {
        // It was the thread's own policy a moment ago, so macOS takes it back.
        let _ = set_downloads_policy(self.before);
    }
}

fn set_downloads_policy(policy: libc::c_int) -> io::Result<()> {
    // SAFETY: takes three plain integers and touches only the calling thread's own policy.
    if unsafe { setiopolicy_np(MATERIALIZE_DATALESS_FILES, THIS_THREAD, policy) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

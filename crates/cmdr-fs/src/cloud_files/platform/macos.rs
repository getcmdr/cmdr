//! macOS has no Cloud Files placeholders; a File Provider (iCloud Drive, OneDrive, Dropbox, Box,
//! Google Drive) marks a file whose bytes live only in the cloud `SF_DATALESS` instead, read off
//! `symlink_metadata` so asking never downloads it.

use std::os::macos::fs::MetadataExt as _;
use std::path::Path;

use super::super::PlaceholderState;

/// `SF_DATALESS` from `<sys/stat.h>` (`libc` doesn't export it).
const SF_DATALESS: u32 = 0x4000_0000;

pub(crate) fn placeholder_state_at(_path: &Path) -> Option<PlaceholderState> {
    None
}

pub(crate) fn is_online_only_at(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.st_flags() & SF_DATALESS != 0)
}

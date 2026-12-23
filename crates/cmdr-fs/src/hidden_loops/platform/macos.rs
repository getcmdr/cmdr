//! macOS names the mount's source and type, so the one rule for a local disk decides.

use std::ffi::{CStr, c_char};
use std::path::Path;

use super::unix::statfs;
use crate::filesystem_kind::mount_is_local_disk;

pub(crate) fn may_hide_links(folder: &Path) -> bool {
    let Some(stat) = statfs(folder) else { return true };
    let (source, fs_type) = (text(&stat.f_mntfromname), text(&stat.f_fstypename));
    !mount_is_local_disk(source.as_deref(), fs_type.as_deref())
}

/// A field `statfs` fills, up to its NUL.
fn text(field: &[c_char]) -> Option<String> {
    let bytes: Vec<u8> = field.iter().map(|c| c.to_ne_bytes()[0]).collect();
    let text = CStr::from_bytes_until_nul(&bytes).ok()?;
    Some(text.to_string_lossy().into_owned())
}

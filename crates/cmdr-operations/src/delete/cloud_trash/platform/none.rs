//! Linux and the browser: nothing evicts a file's contents behind our back, so
//! every location is ordinary and the trash is attempted and left to answer.

use std::fs::Metadata;
use std::path::Path;

pub(crate) fn is_inside_known_cloud_drive(_home: &Path, _path: &Path) -> bool {
    false
}

pub(crate) fn metadata_is_online_only(_metadata: &Metadata) -> bool {
    false
}

//! Windows: no local AI, so no runtime of ours to recognize.

use std::path::Path;

pub(crate) fn is_signed_by_cmdr(_file: &Path) -> bool {
    false
}

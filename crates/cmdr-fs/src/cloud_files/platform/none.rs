//! Linux and the browser have no Cloud Files placeholders and no File Provider stubs.

use super::super::PlaceholderState;
use std::path::Path;

pub(crate) fn placeholder_state_at(_path: &Path) -> Option<PlaceholderState> {
    None
}

pub(crate) fn is_online_only_at(_path: &Path) -> bool {
    false
}

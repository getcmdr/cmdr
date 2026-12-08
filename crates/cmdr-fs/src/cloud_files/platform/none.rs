//! macOS, Linux, and the browser have no Cloud Files placeholders. macOS's evicted files are
//! `SF_DATALESS`, which their own callers read off `stat`.

use super::super::PlaceholderState;
use std::path::Path;

pub(crate) fn placeholder_state_at(_path: &Path) -> Option<PlaceholderState> {
    None
}

//! Linux and the browser have no Cloud Files placeholders and no File Provider stubs.

use super::super::{BytesPlace, PlaceholderState};
use std::io;
use std::marker::PhantomData;
use std::path::Path;

pub(crate) fn placeholder_state_at(_path: &Path) -> Option<PlaceholderState> {
    None
}

pub(crate) fn is_online_only_at(_path: &Path) -> bool {
    false
}

pub(crate) fn provider_name(_home: &Path, _path: &Path) -> Option<String> {
    None
}

pub(crate) fn place_of(path: &Path) -> BytesPlace {
    if crate::disk::metadata(path).is_ok() {
        BytesPlace::OnDevice
    } else {
        BytesPlace::Unknown
    }
}

/// This OS has no switch, so nothing to put back.
pub(crate) struct NoDownloads(PhantomData<*const ()>);

impl NoDownloads {
    pub(crate) fn on_this_thread() -> io::Result<Self> {
        Ok(Self(PhantomData))
    }
}

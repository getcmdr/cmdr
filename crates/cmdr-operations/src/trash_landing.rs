//! Where an item the OS's trash took is now. A leaf, since the trash arms answer it and the
//! journal records it.

use std::path::{Path, PathBuf};

/// Where a trashed item landed, as far as the OS said. In every case it's gone from its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code, reason = "each OS builds the ones its trash can answer")]
pub(crate) enum TrashLanding {
    /// Here, under the name the trash gave it: where an undo moves it back from.
    At(PathBuf),
    /// In the trash, without a word on where (Linux's XDG trash, when its layout doesn't
    /// show it).
    Unreported,
    /// ❗ Nobody can say that it's in the trash at all: Windows' Shell answered "done" and
    /// named no Recycle Bin item, which is how it reports a delete for good.
    MayBeDeleted,
}

impl TrashLanding {
    /// The place in the trash, or [`Unreported`](Self::Unreported) without one.
    #[allow(dead_code, reason = "Windows' arm knows which of the two it is itself")]
    pub(crate) fn reported(in_trash: Option<PathBuf>) -> Self {
        in_trash.map_or(Self::Unreported, Self::At)
    }

    /// The item's place in the trash, when the OS named it.
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::At(path) => Some(path),
            Self::Unreported | Self::MayBeDeleted => None,
        }
    }
}

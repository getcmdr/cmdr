//! What discovery is handed: the parts of a row it can't find out itself. Nothing here is asked
//! again later, so a listing works with one answer from start to end.

use cmdr_fs::volume::Favorite;

use super::{RowIcons, SmbShareLabel};

/// What [`list_locations`](super::list_locations) needs.
pub(crate) struct DiscoverySources {
    /// The stored favorites, in the person's order. ❗ Each publishes a row, a missing one included.
    pub(crate) favorites: Vec<Favorite>,
    /// What every row needs, a favorite's or a volume's.
    pub(crate) rows: RowSources,
}

/// What building any single row needs.
#[derive(Clone, Copy)]
pub(crate) struct RowSources {
    /// Whether the Full Disk Access question is still open. While it is, discovery reads no
    /// protected folder and asks for no icon: either raises a macOS popup over the question.
    pub(crate) fda_pending: bool,
    /// What to call a mounted SMB share.
    pub(crate) share_label: SmbShareLabel,
    /// Where this OS's icons come from.
    pub(crate) icons: RowIcons,
}

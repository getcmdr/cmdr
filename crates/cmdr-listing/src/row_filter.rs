//! What a pane's quick filter keeps: rows whose name matches, whose Finder tags match, or both.
//!
//! One more input to the ONE row predicate ([`super::visible_rows`]), ❌ never a second filter
//! point. How a name matches is `name_filter.rs`'s; a tag matches by its whole name, folded the
//! way Finder folds it (`cmdr_fs::finder_tags::tag_key`).

use cmdr_fs::entry::FileEntry;
use cmdr_fs::finder_tags::tag_key;

use crate::name_filter::NameFilter;

/// A pane's quick filter. Never empty: a pane that filters nothing holds `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RowFilter {
    /// The name half: a row's name has to match it.
    name: Option<NameFilter>,
    /// The tag half, as sorted keys: a row needs ANY of them. Empty keeps every row.
    tag_keys: Vec<String>,
}

impl RowFilter {
    /// A row needs `name` AND any of `tag_keys`; `None` when neither filters anything.
    pub(crate) fn new(name: Option<NameFilter>, mut tag_keys: Vec<String>) -> Option<Self> {
        tag_keys.sort_unstable();
        tag_keys.dedup();
        (name.is_some() || !tag_keys.is_empty()).then_some(Self { name, tag_keys })
    }

    /// Whether the pane shows `entry`, as far as its quick filter goes.
    pub(crate) fn matches(&self, entry: &FileEntry) -> bool {
        (self.tag_keys.is_empty() || entry.tags.iter().any(|tag| self.asks_for(&tag_key(&tag.name))))
            && self.name.as_ref().is_none_or(|name| name.matches(&entry.listed_name()))
    }

    /// Whether a row's tags decide if it shows, so a tag change can add or remove a row.
    pub(crate) fn has_tags(&self) -> bool {
        !self.tag_keys.is_empty()
    }

    /// Whether `key` is one of the tags this asks for.
    pub(crate) fn asks_for(&self, key: &str) -> bool {
        self.tag_keys.iter().any(|asked| asked == key)
    }
}

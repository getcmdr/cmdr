//! The index's half of AppleDouble sidecars: which entries are sidecars, where
//! each format keeps them, and the xattrs a parse holds or a copy reads. The
//! byte codec is `crate::apple_double`; why and how the index pairs them:
//! `DETAILS.md` § "AppleDouble sidecars".

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::Xattr;

use super::raw::RawEntry;
use super::reader::ArchiveEntryReader;
use crate::apple_double::{self, MacosxEntry};

/// Where a format keeps its AppleDouble sidecars, which the index pairs with
/// their items and hides (`crate::apple_double`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SidecarLayout {
    /// Under the root `__MACOSX/` (a Finder-made zip). Read on demand, per item.
    MacosxFolder,
    /// As a `._name` sibling (a macOS tar), and only when the sibling exists.
    /// Read during the parse ([`RawEntry::sidecar_xattrs`]).
    Siblings,
    /// No sidecars (7z): every entry is an item.
    None,
}

/// A zip item's sidecar, read only when something copies the item.
#[derive(Debug, Clone)]
pub(super) struct LazySidecar {
    /// The sidecar entry's own inner path, its read handle's key in the store.
    pub(super) key: Arc<str>,
    /// The size the archive claims for it, checked against the cap before a read.
    pub(super) size: u64,
}

/// What one entry is to the tree once its name is sanitized.
pub(super) enum EntryRole {
    /// A file, folder, or link the tree shows.
    Item,
    /// The `__MACOSX` sidecar of the item at this path.
    MacosxSidecar(String),
    /// Something else under `__MACOSX`: hidden, and nothing reads it.
    MacosxOther,
    /// A `._name` that's the sidecar of this sibling if the sibling exists, and
    /// an ordinary file if it doesn't.
    SiblingCandidate(String),
}

/// The xattrs an index holds from its parse, by the item they're for. The parser
/// limited them as it read them (`raw::XattrBudget`).
// DEFAULT-OK: an empty holding is an archive whose parse met no xattr.
#[derive(Default)]
pub(super) struct HeldXattrs {
    by_path: HashMap<String, Vec<Xattr>>,
}

impl HeldXattrs {
    /// Adds `xattrs` to what's held for `path`.
    pub(super) fn add(&mut self, path: &str, xattrs: Vec<Xattr>) {
        if xattrs.is_empty() {
            return;
        }
        match self.by_path.get_mut(path) {
            Some(held) => held.extend(xattrs),
            None => {
                self.by_path.insert(path.to_string(), xattrs);
            }
        }
    }

    /// Each item's xattrs, one per name: the last one added under it.
    pub(super) fn into_by_path(mut self) -> HashMap<String, Vec<Xattr>> {
        for held in self.by_path.values_mut() {
            // A stable sort, so of one name's xattrs the last added stays last.
            held.sort_by(|a, b| a.name.cmp(&b.name));
            held.dedup_by(|later, kept| {
                let same = later.name == kept.name;
                if same {
                    std::mem::swap(later, kept);
                }
                same
            });
        }
        self.by_path
    }
}

impl LazySidecar {
    /// Whether the size the archive claims fits [`apple_double::MAX_SIDECAR_BYTES`];
    /// logs the skip when it doesn't. Checked before the entry opens, so an
    /// oversized sidecar never starts a decode.
    pub(super) fn claimed_size_fits(&self) -> bool {
        let cap = apple_double::MAX_SIDECAR_BYTES;
        if self.size > cap {
            log::warn!(
                target: "archive",
                "Skipped the {}-byte sidecar {}: past the {cap}-byte cap, so its item lands without its xattrs",
                self.size,
                LogPrivate::file_path(&*self.key)
            );
            return false;
        }
        true
    }

    /// Drains `reader` (opened on this sidecar's entry) into memory, or `None`
    /// (logged) when it inflates past the cap or fails mid-read.
    pub(super) async fn read_capped(&self, mut reader: ArchiveEntryReader) -> Option<Vec<u8>> {
        let cap = apple_double::MAX_SIDECAR_BYTES;
        let mut bytes = Vec::new();
        while let Some(chunk) = reader.next_chunk().await {
            match chunk {
                // The claimed size is the archive's word; the decoder's output is
                // what's bounded.
                Ok(chunk) if (bytes.len() + chunk.len()) as u64 <= cap => bytes.extend_from_slice(&chunk),
                Ok(_) => {
                    log::warn!(target: "archive", "Skipped the sidecar {}: it inflates past the {cap}-byte cap", LogPrivate::file_path(&*self.key));
                    return None;
                }
                Err(e) => {
                    log::debug!(target: "archive", "Couldn't read the sidecar {}: {e:?}", LogPrivate::file_path(&*self.key));
                    return None;
                }
            }
        }
        Some(bytes)
    }
}

/// What the sanitized `path` is to the tree, given the format's `layout`.
pub(super) fn entry_role(path: &str, raw: &RawEntry, layout: SidecarLayout) -> EntryRole {
    match layout {
        SidecarLayout::MacosxFolder => match apple_double::classify_macosx(path) {
            MacosxEntry::Outside => EntryRole::Item,
            MacosxEntry::Sidecar(target) if !raw.is_dir && !raw.is_symlink() => EntryRole::MacosxSidecar(target),
            MacosxEntry::Sidecar(_) | MacosxEntry::Other => EntryRole::MacosxOther,
        },
        SidecarLayout::Siblings if !raw.is_dir && !raw.is_symlink() => {
            apple_double::sibling_sidecar_target(path).map_or(EntryRole::Item, EntryRole::SiblingCandidate)
        }
        SidecarLayout::Siblings | SidecarLayout::None => EntryRole::Item,
    }
}

/// The sibling paths a `._name` candidate shadows that the archive really holds,
/// as an item or as a folder a deeper item implies, given every accepted
/// `(path, role)`.
pub(super) fn present_siblings<'a>(entries: impl Iterator<Item = (&'a str, &'a EntryRole)> + Clone) -> HashSet<String> {
    let wanted: HashSet<&str> = entries
        .clone()
        .filter_map(|(_, role)| match role {
            EntryRole::SiblingCandidate(target) => Some(target.as_str()),
            _ => None,
        })
        .collect();
    let mut present = HashSet::new();
    if wanted.is_empty() {
        return present;
    }
    for (path, role) in entries {
        if !matches!(role, EntryRole::Item) {
            continue;
        }
        let mut prefix = path;
        loop {
            if wanted.contains(prefix) {
                present.insert(prefix.to_string());
            }
            match prefix.rsplit_once('/') {
                Some((parent, _)) => prefix = parent,
                None => break,
            }
        }
    }
    present
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_xattr_added_under_a_name_wins() {
        let xattr = |name: &str, value: &[u8]| Xattr {
            name: name.into(),
            value: value.to_vec(),
        };
        let mut held = HeldXattrs::default();
        held.add("a", vec![xattr("user.x", b"1"), xattr("user.y", b"only")]);
        held.add("a", vec![xattr("user.x", b"2")]);
        held.add("a", vec![xattr("user.x", b"3")]);
        held.add("b", Vec::new());
        let by_path = held.into_by_path();
        assert_eq!(by_path["a"], [xattr("user.x", b"3"), xattr("user.y", b"only")]);
        assert_eq!(by_path.len(), 1);
    }
}

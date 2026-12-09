//! What `favorites.json` holds: the favorites, and the picker letters beside them. Shared by the
//! store (`store.rs`, which loads, caches, and writes it) and the letter rules (`letters.rs`),
//! which is why it's its own module: both read the shape, and neither names the other's internals.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Bump when the on-disk shape changes in an incompatible way.
pub(super) const CURRENT_SCHEMA_VERSION: u32 = 1;

/// A single favorite, persisted verbatim and serialized to the frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    /// Stable random id minted on add. Never derived from `path`.
    pub id: String,
    /// Absolute filesystem path the favorite points at.
    pub path: String,
    /// Display label. Defaults to the path's filename on add; the user can override via rename.
    pub name: String,
    /// Optional unmodified A–Z key that opens this favorite while its menu is visible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    /// The volume the folder lives on. `None` only on an entry written before this field existed
    /// that no listing has claimed yet (`claim_volumes`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<FavoriteVolume>,
}

impl Favorite {
    /// The folder as this OS names it, for a mount lookup, a stat, or the local walker: the
    /// stored path read as an app path (a trailing `/` dropped, each escape decoded at the
    /// crossing) and crossed once in the plain form
    /// (`app_text::native_plain`): the priority walker dedupes it against the plain home and tab
    /// spellings, which a verbatim `\\?\` path never `starts_with`. `None` for a favorite on a
    /// server or a phone (a scheme path) and for text that's no app path here.
    pub(crate) fn native_path(&self) -> Option<PathBuf> {
        crate::app_text::native_plain(&self.path)
    }
}

/// Which volume a favorite's folder lives on, as it was when last seen live.
///
/// ❗ The id is the identity, exactly as a tab's `volumeId` is: a saved share or server and its
/// live volume share it, so a favorite on an offline place still names the row that dials it.
/// `path` is spelled relative to `root`, which is what lets the listing rebase a mount-rooted
/// favorite when its volume comes back at another mount point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteVolume {
    /// The registry id (`cmdr_fs::volume::ids`, `mtp_ids`), ❌ never derived here.
    pub id: String,
    /// The volume's root when the favorite was added or last claimed: what `path` is under.
    pub root: String,
    /// What the volume was called then, for wording a pick when the volume has no row at all
    /// (an unplugged phone, a forgotten server).
    pub name: String,
}

/// On-disk shape. `_schemaVersion` lets future versions detect incompatible files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FavoritesStore {
    #[serde(rename = "_schemaVersion")]
    pub(super) schema_version: u32,
    #[serde(default)]
    pub(super) favorites: Vec<Favorite>,
    /// The picker letters of rows that aren't favorites, by volume id (`letters.rs`). Additive,
    /// like `shortcut`: no schema bump.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) volume_shortcuts: BTreeMap<String, String>,
    /// Which set of default letters this store was offered (`letters::CURRENT_DEFAULT_LETTERS`);
    /// `0` for none yet, which is every store written before letters had defaults.
    #[serde(default)]
    pub(super) default_letters: u32,
}

impl Default for FavoritesStore {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            favorites: Vec::new(),
            volume_shortcuts: BTreeMap::new(),
            default_letters: 0,
        }
    }
}

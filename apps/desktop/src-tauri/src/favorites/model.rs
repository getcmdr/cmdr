//! What `favorites.json` holds: the favorites, and the picker letters beside them. Shared by the
//! store (`store.rs`, which loads, caches, and writes it) and the letter rules (`letters.rs`),
//! which is why it's its own module: both read the shape, and neither names the other's internals.

pub use cmdr_fs::volume::{Favorite, FavoriteVolume};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::state_recovery::person_list::{PersonEntry, PersonList};
use std::collections::BTreeMap;

/// Bump when the on-disk shape changes in an incompatible way.
pub(super) const CURRENT_SCHEMA_VERSION: u32 = 1;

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

impl PersonList for FavoritesStore {
    const ORDERED: bool = true;

    fn person_entries(&self) -> Vec<PersonEntry> {
        let favorites = self.favorites.iter().map(|favorite| PersonEntry {
            id: favorite.id.clone(),
            label: Some(favorite.name.clone()),
            set: json!([favorite.name, favorite.path, favorite.shortcut]),
        });
        let letters = self.volume_shortcuts.iter().map(|(volume_id, letter)| PersonEntry {
            id: format!("letter {volume_id}"),
            label: None,
            set: json!(letter),
        });
        favorites.chain(letters).collect()
    }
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

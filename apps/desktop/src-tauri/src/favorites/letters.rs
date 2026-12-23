//! The location picker's letters: ONE A–Z space shared by the favorites and every other picker
//! row (a drive, a cloud drive, the Servers row, a saved place, a phone), like drive letters in
//! Total Commander.
//!
//! - A favorite's letter is its `Favorite::shortcut`; any other row's lives in
//!   `FavoritesStore::volume_shortcuts`, by VOLUME ID, so it survives a share disconnecting, a
//!   restart, and an update, and a saved place that isn't connected keeps it.
//! - A letter has one owner: assigning one moves it off whichever row held it, favorite or not.
//! - Defaults are an explicit, versioned step ([`apply_default_letters`], `default_letters`):
//!   ❗ it only fills a letter nobody holds, on a row that has none. Never a letter the user set.
//!
//! The listing publishes every row's letter as one map ([`row_letters`]), keyed the way the
//! picker keys its rows: `fav-<id>` for a favorite, the volume id for the rest.

use std::collections::BTreeMap;

use super::model::FavoritesStore;

/// Which set of default letters [`apply_default_letters`] offers. Bump it to offer a new set to
/// every existing store, once.
pub(super) const CURRENT_DEFAULT_LETTERS: u32 = 1;

/// The letters a fresh store would carry: favorites by their (app) path, other rows by volume id.
#[derive(Debug, Clone, Default)]
pub(super) struct DefaultLetters {
    pub favorites: Vec<(String, char)>,
    pub volumes: Vec<(String, char)>,
}

/// One ASCII letter, uppercased; `None` clears. `Err` for anything else.
pub(crate) fn normalize_letter(letter: Option<&str>) -> Result<Option<String>, ()> {
    match letter {
        Some(letter) if letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic() => {
            Ok(Some(letter.to_ascii_uppercase()))
        }
        Some(_) => Err(()),
        None => Ok(None),
    }
}

/// Whether any row holds `letter`.
fn is_taken(store: &FavoritesStore, letter: &str) -> bool {
    store.favorites.iter().any(|f| f.shortcut.as_deref() == Some(letter))
        || store.volume_shortcuts.values().any(|held| held == letter)
}

/// Takes `letter` off whichever row holds it.
fn release(store: &mut FavoritesStore, letter: &str) {
    for favorite in &mut store.favorites {
        if favorite.shortcut.as_deref() == Some(letter) {
            favorite.shortcut = None;
        }
    }
    store.volume_shortcuts.retain(|_, held| held != letter);
}

/// Gives the favorite `id` the letter, moving it off its previous owner; `None` clears it. Invalid
/// input and unknown ids leave the store untouched. Returns whether anything changed.
pub(super) fn set_favorite_letter(store: &mut FavoritesStore, id: &str, letter: Option<&str>) -> bool {
    let Ok(letter) = normalize_letter(letter) else {
        return false;
    };
    let Some(target) = store.favorites.iter().position(|f| f.id == id) else {
        return false;
    };
    if store.favorites[target].shortcut == letter {
        return false;
    }
    if let Some(letter) = &letter {
        release(store, letter);
    }
    store.favorites[target].shortcut = letter;
    true
}

/// Gives the picker row of volume `volume_id` the letter, moving it off its previous owner; `None`
/// clears it. Any id is accepted, a row that isn't listed right now included: that's what lets a
/// saved share keep its letter while it's away. A favorite's row id (`fav-…`) and an empty id
/// change nothing. Returns whether anything changed.
pub(super) fn set_volume_letter(store: &mut FavoritesStore, volume_id: &str, letter: Option<&str>) -> bool {
    if volume_id.is_empty() || volume_id.starts_with(super::FAVORITE_ROW_PREFIX) {
        return false;
    }
    let Ok(letter) = normalize_letter(letter) else {
        return false;
    };
    if store.volume_shortcuts.get(volume_id) == letter.as_ref() {
        return false;
    }
    match letter {
        Some(letter) => {
            release(store, &letter);
            store.volume_shortcuts.insert(volume_id.to_string(), letter);
        }
        None => {
            store.volume_shortcuts.remove(volume_id);
        }
    }
    true
}

/// Offers `defaults` once per [`CURRENT_DEFAULT_LETTERS`]: a default lands only where its letter
/// is free and its row has no letter yet, so ❗ a letter the user set, or one they gave another
/// row, always wins. A favorite counts as the default row when its path is the seeded path. Returns
/// whether anything changed (the version mark included).
pub(super) fn apply_default_letters(store: &mut FavoritesStore, defaults: &DefaultLetters) -> bool {
    if store.default_letters >= CURRENT_DEFAULT_LETTERS {
        return false;
    }
    for (path, letter) in &defaults.favorites {
        let letter = letter.to_string();
        if is_taken(store, &letter) {
            continue;
        }
        if let Some(favorite) = store
            .favorites
            .iter_mut()
            .find(|f| f.shortcut.is_none() && same_path(&f.path, path))
        {
            favorite.shortcut = Some(letter);
        }
    }
    for (volume_id, letter) in &defaults.volumes {
        let letter = letter.to_string();
        if store.volume_shortcuts.contains_key(volume_id) || is_taken(store, &letter) {
            continue;
        }
        store.volume_shortcuts.insert(volume_id.clone(), letter);
    }
    store.default_letters = CURRENT_DEFAULT_LETTERS;
    true
}

/// Trailing slashes aside, the same path.
fn same_path(a: &str, b: &str) -> bool {
    let trim = |p: &str| {
        let trimmed = p.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        }
    };
    trim(a) == trim(b)
}

/// Moves a volume row's letter to the id the same place has now (a saved server or share that
/// moved to a new address). Returns whether anything changed.
pub(super) fn follow_volume_id(store: &mut FavoritesStore, old_id: &str, new_id: &str) -> bool {
    if old_id == new_id {
        return false;
    }
    let Some(letter) = store.volume_shortcuts.remove(old_id) else {
        return false;
    };
    store.volume_shortcuts.insert(new_id.to_string(), letter);
    true
}

/// Frees the letters of rows gone for good (a forgotten saved server's places), so no letter stays
/// reserved for a row that can't come back. ❌ Not for a row that's merely away: a disconnected
/// place keeps its letter. Returns whether anything changed.
pub(super) fn forget_volume_letters(store: &mut FavoritesStore, volume_ids: &[String]) -> bool {
    let before = store.volume_shortcuts.len();
    store.volume_shortcuts.retain(|id, _| !volume_ids.contains(id));
    store.volume_shortcuts.len() != before
}

/// Every row's letter, keyed by the picker's row id: `fav-<id>` for a favorite, the volume id for
/// the rest.
pub(super) fn row_letters(store: &FavoritesStore) -> BTreeMap<String, String> {
    let favorites = store.favorites.iter().filter_map(|f| {
        f.shortcut.as_ref().map(|letter| {
            (
                cmdr_fs::volume::favorite_volume_id(&f.id).into_unswept(),
                letter.clone(),
            )
        })
    });
    favorites
        .chain(
            store
                .volume_shortcuts
                .iter()
                .map(|(id, letter)| (id.clone(), letter.clone())),
        )
        .collect()
}

#[cfg(test)]
#[path = "letters_tests.rs"]
mod tests;

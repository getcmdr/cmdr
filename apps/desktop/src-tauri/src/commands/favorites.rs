//! IPC commands for user-editable favorites.
//!
//! Pass-throughs over the `favorites::store` module. Each mutation persists `favorites.json`
//! (a filesystem write, so it runs on the blocking pool with a timeout) and then re-emits
//! `volumes-changed` so every surface listing favorites refreshes live (subscribe-don't-poll).
//! Listing rides the existing `list_volumes` / `volumes-changed` path, so there's no
//! `list_favorites` command.
//!
//! Adding goes through THE add gate (`crate::favorite_gate`), which decides whether a path is
//! somewhere a favorite can point.

use serde::{Deserialize, Serialize};

use crate::favorite_gate::{self, AddFavoriteError, persist};
use crate::favorites::store;
use cmdr_fs::deadline::DeadlineError;

/// Adds a favorite for `path`, on the volume the add gate names. When `name` is omitted, the label
/// defaults to the path's filename. A re-add of the same folder on the same volume moves the
/// existing favorite rather than adding a second.
///
/// Refuses a path a favorite can't point at (`favorite_gate.rs`). The frontend greys its add
/// affordance out on the pane's kind, but that's an affordance and this is the enforcement: the MCP
/// `favorites` tool and the native folder-row menus never touch that frontend predicate.
///
/// A folder on an SMB share nothing has saved (Finder mounted it) saves the share first, unpinned
/// (`network::smb_saved_shares::remember_favorited_share`): otherwise nothing could dial the
/// favorite once the share unmounts.
#[tauri::command]
#[specta::specta]
pub async fn add_favorite(path: String, name: Option<String>) -> Result<(), AddFavoriteError> {
    favorite_gate::add_favorite(path, name).await
}

/// Removes a favorite by id. No-op when the id isn't present.
#[tauri::command]
#[specta::specta]
pub async fn remove_favorite(id: String) -> Result<(), DeadlineError> {
    persist(move || {
        store::remove(&id);
        Ok(())
    })
    .await?;
    crate::volume_broadcast::emit_volumes_changed();
    Ok(())
}

/// Renames a favorite by id. No-op when the id isn't present.
///
/// Takes no path and can't move one, so the add gate doesn't apply: a favorite that passed it
/// stays where it was pointed.
#[tauri::command]
#[specta::specta]
pub async fn rename_favorite(id: String, name: String) -> Result<(), DeadlineError> {
    persist(move || {
        store::rename(&id, &name);
        Ok(())
    })
    .await?;
    crate::volume_broadcast::emit_volumes_changed();
    Ok(())
}

/// Assigns or clears a favorite's picker letter. Reusing a letter transfers it from whichever row
/// held it (`favorites/letters.rs`).
#[tauri::command]
#[specta::specta]
pub async fn set_favorite_shortcut(id: String, shortcut: Option<String>) -> Result<(), SetShortcutError> {
    check_letter(shortcut.as_deref())?;
    persist(move || {
        store::set_shortcut(&id, shortcut.as_deref());
        Ok(())
    })
    .await?;
    crate::volume_broadcast::emit_volumes_changed();
    Ok(())
}

/// Assigns or clears the picker letter of a row that isn't a favorite (a drive, a cloud drive, the
/// Servers row, a saved place, a phone), by its volume id. The id needn't be listed right now: a
/// saved share keeps its letter while it's away. Reusing a letter transfers it from whichever row
/// held it (`favorites/letters.rs`). A letter also pins a saved server's row; clearing it doesn't
/// unpin.
#[tauri::command]
#[specta::specta]
pub async fn set_volume_shortcut(volume_id: String, shortcut: Option<String>) -> Result<(), SetShortcutError> {
    check_letter(shortcut.as_deref())?;
    if volume_id.is_empty() || volume_id.starts_with(crate::favorites::FAVORITE_ROW_PREFIX) {
        return Err(SetShortcutError::NotAVolumeRow);
    }
    persist(move || {
        store::set_volume_shortcut(&volume_id, shortcut.as_deref());
        // ❗ A letter pins a saved server, so its row (and the letter) stays in the picker while
        // it's disconnected; a clear leaves the pin (`favorites/DETAILS.md` § Picker letters).
        if shortcut.is_some() {
            crate::saved_servers::set_pinned(&volume_id, true);
        }
        Ok(())
    })
    .await?;
    crate::volume_broadcast::emit_volumes_changed();
    Ok(())
}

/// One ASCII letter, or `None` to clear.
fn check_letter(shortcut: Option<&str>) -> Result<(), SetShortcutError> {
    crate::favorites::letters::normalize_letter(shortcut)
        .map(|_| ())
        .map_err(|()| SetShortcutError::InvalidLetter)
}

/// A shortcut must be one ASCII letter; deadline variants match the other favorite edits.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SetShortcutError {
    InvalidLetter,
    /// `set_volume_shortcut` named a favorite's row (`fav-…`) or no row at all: a favorite's letter
    /// goes through `set_favorite_shortcut`.
    NotAVolumeRow,
    TimedOut,
    Unexpected {
        detail: String,
    },
}

impl From<DeadlineError> for SetShortcutError {
    fn from(error: DeadlineError) -> Self {
        match error {
            DeadlineError::TimedOut => Self::TimedOut,
            DeadlineError::Unexpected { detail } => Self::Unexpected { detail },
        }
    }
}

/// Reorders the favorites to match `ordered_ids`. Unknown ids are ignored; favorites missing from
/// the list are appended in their current order, so a stale order never drops an entry.
#[tauri::command]
#[specta::specta]
pub async fn reorder_favorites(ordered_ids: Vec<String>) -> Result<(), DeadlineError> {
    persist(move || {
        store::reorder(&ordered_ids);
        Ok(())
    })
    .await?;
    crate::volume_broadcast::emit_volumes_changed();
    Ok(())
}

#[cfg(test)]
#[path = "favorites_letter_pin_test.rs"]
mod letter_pin_tests;

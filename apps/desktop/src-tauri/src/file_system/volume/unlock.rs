//! Handing a password to whatever password-locked container a path leads into (an
//! encrypted archive, a restic repo).
//!
//! One seam for every kind of lock: the path resolves to its volume, and the
//! volume answers through `Volume::as_password_locked` (❌ never a downcast list
//! of concrete backends). The typed [`UnlockOutcome`] says what happened: an
//! archive only STORES the password (a wrong one surfaces on the retry as the
//! typed `NeedsPassword { wrong_attempt: true, .. }`), while a repo checks it before
//! answering `Unlocked` or `WrongPassword`.
//!
//! A repo check runs a key derivation and opens the repo, which takes seconds on
//! a slow NAS, so an unlock carries its own budget and takes a cancel token. Both
//! DROP the unlock rather than detach it (`cmdr_fs::deadline` detaches): a
//! detached unlock would keep the password after the caller was told it didn't.
//! Dropping is sound because `PasswordLocked::unlock` is cancel-safe by contract.
//! The Keychain save is a separate step (`PasswordLocked::remember_password`),
//! run only once a verified answer is in and nobody cancelled, and never
//! dropped: a store write can't be taken back. A Cancel that lands as the unlock
//! answers still wins, and the container forgets the password.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{RoutedKind, UnlockOutcome, Volume, VolumeError};
use crate::volume_registry::get_volume_manager;

/// Why an unlock or a forget didn't reach a container. A wrong password is
/// never here: it's `Ok(UnlockOutcome::WrongPassword)`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UnlockError {
    /// `volume_id` isn't registered (an unmount race).
    VolumeNotFound {
        /// The id that no longer resolves.
        volume_id: String,
    },
    /// The path leads into nothing password-locked (a since-changed path, or a
    /// programming error).
    NotLocked,
    /// The container couldn't be asked (its disk went away mid-unlock).
    Volume {
        /// What the volume answered.
        error: VolumeError,
    },
    /// The unlock outran its budget. Nothing was kept.
    TimedOut,
    /// The caller called it off. Nothing was kept.
    Cancelled,
}

/// The unlock itself, for the dialog (`commands::file_system::unlock_container`) and
/// the MCP `unlock` tool alike, so both put a password in the same one place.
///
/// ❗ The only place either surface may hand over a password. It goes straight
/// to the container and is never copied anywhere a resource, a log line, an
/// error, or a tool result can reach.
pub(crate) async fn unlock_within(
    parent_volume_id: &str,
    path: &str,
    password: String,
    remember: bool,
    cancel: &CancellationToken,
    budget: Duration,
) -> Result<UnlockOutcome, UnlockError> {
    // The unlock consumes the password; the credential store may get this copy
    // once the answer is in.
    let to_file = password.clone();
    let unlock = async {
        let volume = resolve(parent_volume_id, path).await?;
        let locked = volume.as_password_locked().ok_or(UnlockError::NotLocked)?;
        let outcome = locked
            .unlock(password)
            .await
            .map_err(|error| UnlockError::Volume { error })?;
        Ok((outcome, volume))
    };
    // Dropping the losing branch is the cancel: see the module header.
    let (outcome, volume) = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(UnlockError::Cancelled),
        () = tokio::time::sleep(budget) => return Err(UnlockError::TimedOut),
        answer = unlock => answer?,
    };
    let Some(locked) = volume.as_password_locked() else {
        return Err(UnlockError::NotLocked);
    };
    // A Cancel that landed as the unlock answered still wins: the person saw
    // "cancelled", so the container forgets the password it just kept.
    if cancel.is_cancelled() {
        locked.forget_password();
        return Err(UnlockError::Cancelled);
    }
    // Only now, with a verified answer nobody cancelled, does the password go
    // to the credential store, awaited to the end and outside the cancel and
    // the budget: a store write can't be taken back.
    if outcome == UnlockOutcome::Unlocked {
        locked.remember_password(to_file, remember).await;
    }
    Ok(outcome)
}

/// The volume serving `path`, sent text read at the command edge
/// (`wire_path::on_volume`): a `..` or a relative path is refused, logged as the
/// sender bug it is (the frontend and the MCP tool both send a prompt's path).
pub(crate) async fn resolve(parent_volume_id: &str, path: &str) -> Result<Arc<dyn Volume>, UnlockError> {
    let path = crate::wire_path::on_volume(path).map_err(|refused| UnlockError::Volume { error: refused.into() })?;
    let manager = get_volume_manager();
    // An archive inside an archive is unlocked through ITS volume even at its own
    // path, where `resolve` answers the archive around it: a pane listing it was
    // refused by it, and it hands a password on to the archive around it when the
    // refusal can only have been that one's (`cmdr-archive`'s `locked_level`).
    let entered = manager.resolve_to_list(parent_volume_id, &path).await;
    let resolved = if entered.routed == Some(RoutedKind::NestedArchive) {
        entered
    } else {
        manager.resolve(parent_volume_id, &path).await
    };
    resolved.volume.ok_or_else(|| UnlockError::VolumeNotFound {
        volume_id: parent_volume_id.to_string(),
    })
}

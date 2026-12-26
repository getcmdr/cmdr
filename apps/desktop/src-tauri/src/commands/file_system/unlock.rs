//! Unlock commands: hand a password to whatever password-locked container a
//! path leads into (an encrypted archive, a restic repo), or forget it.
//!
//! The unlock itself, and why it's dropped rather than detached, is
//! `file_system/volume/unlock.rs`, which the agent tools' `unlock` calls too.
//!
//! The dialog cancels by naming the unlock: it picks an `unlock_id`, passes it
//! to `unlock_container`, and hands the same id to `cancel_container_unlock`
//! when the person presses Cancel mid-spinner. Two IPC calls aren't ordered, so
//! a cancel that arrives first leaves a cancelled token behind that the unlock
//! then picks up.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::IgnorePoison;
use crate::file_system::volume::unlock::{resolve, unlock_within};
use crate::file_system::volume::{PasswordForgotten, UnlockOutcome, VolumeError};
use crate::volume_registry::get_volume_manager;
use cmdr_fs::volume::UnlockError;

/// How long an unlock may take. Covers a repo's key derivation plus its open
/// over a slow NAS; an archive answers at once.
const UNLOCK_BUDGET: Duration = Duration::from_secs(30);

/// The dialog's in-flight unlocks by id, plus cancels that overtook theirs.
static IN_FLIGHT: LazyLock<Mutex<HashMap<String, CancellationToken>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Past this many entries, a cancel sweeps out the cancelled ones. Those are
/// cancels whose unlock already finished (nothing will claim them) or unlocks
/// already on their way out (they hold their own clone), so dropping them is
/// harmless. Only a dialog writes here, one unlock at a time, so it's never near.
const IN_FLIGHT_SWEEP_AT: usize = 32;

/// Takes the token for `unlock_id`: the one an earlier cancel left (already
/// cancelled), or a fresh one.
fn claim_unlock(unlock_id: &str) -> CancellationToken {
    IN_FLIGHT
        .lock_ignore_poison()
        .entry(unlock_id.to_string())
        .or_default()
        .clone()
}

/// Drops the entry when its unlock ends, however it ends.
struct InFlightGuard(String);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT.lock_ignore_poison().remove(&self.0);
    }
}

/// The ids the registry holds, for tests.
#[cfg(test)]
pub(crate) fn in_flight_unlocks() -> Vec<String> {
    IN_FLIGHT.lock_ignore_poison().keys().cloned().collect()
}

/// Tries `password` on the container at `path` on `parent_volume_id`, keeping
/// it on success and saving it to the Keychain when `remember` is set and the
/// container keeps such a thing (an archive ignores `remember`).
///
/// `path` may be the container itself OR any path inside it: both resolve to
/// the same volume, so the frontend passes whichever it has in hand.
/// `unlock_id` is the caller's name for this unlock, which
/// `cancel_container_unlock` takes.
#[tauri::command]
#[specta::specta]
pub async fn unlock_container(
    parent_volume_id: String,
    path: String,
    password: String,
    remember: bool,
    unlock_id: String,
) -> Result<UnlockOutcome, UnlockError> {
    let cancel = claim_unlock(&unlock_id);
    let _in_flight = InFlightGuard(unlock_id);
    unlock_within(&parent_volume_id, &path, password, remember, &cancel, UNLOCK_BUDGET).await
}

/// Drops the unlock the caller named: it answers `Cancelled` and keeps nothing,
/// saving nothing to the Keychain. A no-op for an unlock that already answered;
/// one that hasn't started yet is cancelled the moment it does.
#[tauri::command]
#[specta::specta]
pub async fn cancel_container_unlock(unlock_id: String) {
    let mut in_flight = IN_FLIGHT.lock_ignore_poison();
    if in_flight.len() >= IN_FLIGHT_SWEEP_AT {
        in_flight.retain(|_, token| !token.is_cancelled());
    }
    in_flight.entry(unlock_id).or_default().cancel();
}

/// Forgets the password the container at `path` holds in memory (the person
/// cancelled the prompt, or the frontend is resetting state). A no-op when it
/// holds none.
#[tauri::command]
#[specta::specta]
pub async fn forget_container_password(parent_volume_id: String, path: String) -> Result<(), UnlockError> {
    let volume = resolve(&parent_volume_id, &path).await?;
    volume
        .as_password_locked()
        .ok_or(UnlockError::NotLocked)?
        .forget_password();
    Ok(())
}

/// Forgets the password of the container at `path` everywhere it's kept, as the
/// person asked: in memory, in the Keychain, and in anything opened with it, so
/// the next read asks again. Answers whether the Keychain let go of its copy;
/// the container is locked for this session either way.
///
/// Every saved copy goes, whichever route filed it: the container gets every
/// mount root the registry knows for `parent_volume_id`, so a share mounted
/// twice loses the copy filed through its other mount too.
///
/// Within the unlock's budget, detached rather than dropped past it: a Keychain
/// call that hangs answers `TimedOut` and the forget still runs to its end.
#[tauri::command]
#[specta::specta]
pub async fn forget_saved_container_password(
    parent_volume_id: String,
    path: String,
) -> Result<PasswordForgotten, UnlockError> {
    let volume = resolve(&parent_volume_id, &path).await?;
    if volume.as_password_locked().is_none() {
        return Err(UnlockError::NotLocked);
    }
    let parent_roots = get_volume_manager().known_roots(&parent_volume_id);
    cmdr_fs::deadline::timeout_detached_typed(
        UNLOCK_BUDGET,
        || UnlockError::TimedOut,
        |crashed| UnlockError::Volume {
            error: VolumeError::IoError {
                message: format!("the forget stopped: {crashed}").into(),
                raw_os_error: None,
            },
        },
        async move {
            let locked = volume.as_password_locked().ok_or(UnlockError::NotLocked)?;
            Ok(locked.forget_saved_password(&parent_roots).await)
        },
    )
    .await
}

#[cfg(test)]
#[path = "unlock_test.rs"]
mod unlock_test;

//! The two commands behind a share list's "Use the password macOS saved", and the proof one of
//! them hands on to the read.
//!
//! ❗ Everything that can mint a [`PersonAsked`] is in this file. Rust lets a module's children see
//! its private fields, so this file stays a leaf: ❌ no `mod` here, tests included, and ❌ no
//! constructor, `Default`, `Deserialize`, or `From` for it. The parent module can't build one.

use super::SystemSavedAccount;
use crate::network::{NetworkHost, ShareListError, ShareListResult};

/// Proof that a person's action sent the call that reads the password macOS saved (the
/// consent dialog it raises would be a surprise anywhere else). ❗ Its field is private to
/// this module, so only the commands below can mint one: a background thread, a prefetch,
/// an upgrade sweep, or a launch path has none to pass to
/// `network::system_saved_password::read_once`.
pub struct PersonAsked(());

/// The account macOS saved a password under for `host`'s server, and whether that password
/// may still be tried this run, for the share list's sign-in sheet: it pre-fills the
/// username and decides whether to offer "Use the password macOS saved". Attributes only:
/// ❌ never raises the consent dialog. `None` off macOS, or when nothing is saved.
#[tauri::command]
#[specta::specta]
pub async fn system_saved_smb_account(host: NetworkHost) -> Option<SystemSavedAccount> {
    super::account_for(&host).await
}

/// Lists `host`'s shares with the password macOS saved for its server, for a person who
/// opened a share list that needs a sign-in Cmdr has none of its own for, or who pressed
/// "Use the password macOS saved". Raises the consent dialog, at most once per server per
/// run. `Ok(None)`: nothing to try (none saved, denied, or already asked).
#[tauri::command]
#[specta::specta]
pub async fn list_shares_with_system_saved_password(
    host: NetworkHost,
    app_handle: tauri::AppHandle,
) -> Result<Option<ShareListResult>, ShareListError> {
    let asked = PersonAsked(());
    let data_dir = crate::config::resolved_app_data_dir(&app_handle).ok();
    crate::network::share_list_sign_in::list_with_system_saved_password(data_dir.as_deref(), &asked, &host).await
}

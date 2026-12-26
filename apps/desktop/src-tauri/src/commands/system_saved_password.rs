//! The commands behind "Use the password macOS saved", on a share list and on a mounted share.
//!
//! ❗ The one file that says a person asked ([`PersonAsked::just_now`], which the root `clippy.toml`
//! refuses anywhere else): each command here is one press or one opened share list, ❌ never a
//! prefetch or a retry.

use crate::network::smb_connect_directly::{self, UpgradeResult};
use crate::network::system_saved_password::{self, PersonAsked, SystemSavedAccount};
use crate::network::{NetworkHost, ShareListError, ShareListResult};

/// The account macOS saved a password under for `host`'s server, and whether that password
/// may still be tried this run, for the share list's sign-in sheet: it pre-fills the
/// username and decides whether to offer "Use the password macOS saved". Attributes only:
/// ❌ never raises the consent dialog. `None` off macOS, or when nothing is saved.
#[tauri::command]
#[specta::specta]
pub async fn system_saved_smb_account(host: NetworkHost) -> Option<SystemSavedAccount> {
    system_saved_password::account_for(&host).await
}

/// Lists `host`'s shares with the password macOS saved for its server, for a person who
/// opened a share list that needs a sign-in Cmdr has none of its own for, or who pressed
/// "Use the password macOS saved". Raises the consent dialog, at most once per server per
/// run. `Ok(None)`: nothing to try (none saved, denied, or already asked).
#[tauri::command]
#[specta::specta]
pub async fn list_shares_with_system_saved_password(
    host: NetworkHost,
) -> Result<Option<ShareListResult>, ShareListError> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the person opened a share list that needs a sign-in, or pressed \"Use the password macOS saved\""
    )]
    let asked = PersonAsked::just_now();
    let app = crate::network_host::network();
    crate::network::share_list_sign_in::list_with_system_saved_password(
        app.data_dir.as_deref(),
        &asked,
        &host,
        &*app.events,
    )
    .await
}

/// Upgrades an OS-mounted SMB volume to a direct smb2 connection using the password
/// another app (Finder) already saved in the login keychain, so the user doesn't retype
/// it. Reading it raises the macOS consent dialog, so this is **user-initiated only**:
/// never call it at startup. Where there's no system keychain, it asks for the password.
#[tauri::command]
#[specta::specta]
pub async fn upgrade_to_smb_volume_using_saved_password(volume_id: String) -> UpgradeResult {
    #[expect(
        clippy::disallowed_methods,
        reason = "the person pressed \"Use the password macOS saved\" on a mounted share"
    )]
    let asked = PersonAsked::just_now();
    // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
    Box::pin(smb_connect_directly::connect_directly_with_system_saved_password(
        crate::network_host::network(),
        &volume_id,
        &asked,
    ))
    .await
}

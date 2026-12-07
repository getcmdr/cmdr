//! Windows: Credential Manager, where Explorer's "Remember my credentials" (and Cmdr's own
//! Remember, `os_mount::remember_os_sign_in`) keeps a server's SMB sign-in. Its account is
//! readable with no prompt, so the sign-in sheet pre-fills it; its password isn't readable at
//! all outside Windows' own sign-in (`os_mount/platform/windows/credential_manager.rs`), so
//! there's no password to offer, and a mount that names no account signs in with it anyway.

use crate::network::NetworkHost;
use crate::network::keychain::SmbCredentials;

/// Only Windows' own SMB client can read the password.
pub(crate) const READS_PASSWORD: bool = false;

/// The names a UNC path may have reached the server by: where it's dialed, its hostname, and
/// its discovery name.
pub(crate) fn candidates(host: &NetworkHost) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in [
        host.ip_address.as_deref(),
        host.hostname.as_deref(),
        Some(host.name.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            names.push(name.to_string());
        }
    }
    names
}

pub(crate) fn saved_account(candidates: &[String]) -> Option<String> {
    candidates
        .iter()
        .find_map(|name| crate::network::os_mount::platform::os_saved_account(name))
}

pub(crate) fn saved_password(_candidates: &[String]) -> Option<SmbCredentials> {
    None
}

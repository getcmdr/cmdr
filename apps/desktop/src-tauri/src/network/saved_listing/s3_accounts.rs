//! The S3 half of the saved-server listing: an account's saved places grouped into
//! one account.

use crate::network::s3_known_places;
use cmdr_fs::volume::VolumeId;
use cmdr_saved_servers::{SavedPlace, SavedServer, ServerNameSource, ServerProtocol};

/// Every saved S3 place, grouped under its ACCOUNT: one [`SavedServer`] per
/// endpoint plus access key id, its places the saved buckets (and the root,
/// when saved), each with its own id and pin.
///
/// ❗ The account's id is its ROOT place's id (`cmdr_saved_servers::s3_account_id`),
/// which names the account whether or not the root is saved. The account row
/// carries no pin of its own: its places do, the way an SMB host's shares do.
///
/// ❗ The account row carries the NAME (the one a person typed, else
/// `key id@host`), and each bucket place reads as its bucket; the root place
/// reads as the account (`s3_known_places::place_label`), which the Servers list
/// opens as the account's own row (`network/servers_listing.rs`).
pub(super) fn s3_accounts(
    manager: &crate::volume_registry::VolumeManager,
    app_roots: &std::collections::HashMap<VolumeId, String>,
) -> Vec<SavedServer> {
    let mut accounts: Vec<SavedServer> = Vec::new();
    for entry in s3_known_places::all() {
        let Ok(params) = entry.params() else {
            log::warn!(target: "volume", "a saved S3 place's provider no longer makes an endpoint; leaving it out of the listing");
            continue;
        };
        let volume_id = cmdr_saved_servers::s3_place_id(&params);
        let Some(app_root) = app_roots.get(&volume_id).cloned() else {
            log::warn!(target: "volume", "a saved S3 place has no place in the volume listing; leaving it out");
            continue;
        };
        let account_id = cmdr_saved_servers::s3_account_id(&params);
        let place = SavedPlace {
            connected: manager.get(&volume_id).is_some(),
            volume_id: volume_id.into_unswept(),
            name: s3_known_places::place_label(&entry),
            pinned: entry.pinned,
            app_root,
            username: Some(entry.access_key_id.clone()),
            auto_reconnect: Some(entry.auto_reconnect),
        };
        let is_root = entry.bucket.is_none();
        match accounts.iter_mut().find(|account| account.id == account_id.as_str()) {
            Some(account) => {
                account.places.push(place);
                if account.last_connected_at.as_deref() < Some(entry.last_connected_at.as_str()) {
                    account.last_connected_at = Some(entry.last_connected_at.clone());
                }
                if is_root {
                    account.auto_reconnect = Some(entry.auto_reconnect);
                }
            }
            None => accounts.push(SavedServer {
                id: account_id.into_unswept(),
                protocol: ServerProtocol::S3,
                display_name: s3_known_places::account_label(&entry),
                name_source: ServerNameSource::of_account(&s3_known_places::account_name(&entry)),
                address: s3_address(&entry.provider, params.host()),
                username: Some(entry.access_key_id.clone()),
                pinned: false,
                last_connected_at: Some(entry.last_connected_at.clone()),
                auto_reconnect: Some(entry.auto_reconnect),
                places: vec![place],
                awaiting_first_connect: false,
                saved_from_mount: false,
            }),
        }
    }
    accounts
}

/// What the Servers list shows as an S3 account's address: the endpoint URL for "Other",
/// the endpoint host for a preset.
fn s3_address(provider: &cmdr_saved_servers::S3ProviderChoice, host: &str) -> String {
    match provider {
        cmdr_saved_servers::S3ProviderChoice::Other { endpoint, .. } => endpoint.trim().to_string(),
        _ => host.to_string(),
    }
}

#[cfg(test)]
#[path = "s3_accounts_test.rs"]
mod s3_accounts_test;

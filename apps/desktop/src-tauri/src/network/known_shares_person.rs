//! What a person would recognize in the SMB share history, for the unsaved-list notice. A child of
//! `known_shares`, whose store keeps the choices private.

use serde_json::json;

use super::{KnownSharesStore, share_key};
use crate::network::server_list_file::{PersonEntry, PersonList};
use crate::network::share_choices::ShareRef;

impl PersonList for KnownSharesStore {
    fn person_entries(&self) -> Vec<PersonEntry> {
        // The connection facts Cmdr learns by itself (address, GUID, mount path) are left out, and
        // so are pending moves.
        let rows = self.known_network_shares.iter().map(|row| PersonEntry {
            id: share_key(&row.server_name, &row.share_name),
            label: Some(row.share_name.clone()),
            set: json!([row.username, row.pinned]),
        });
        let choice = |kind: &str, share: &ShareRef, set| PersonEntry {
            id: format!("{kind} {}", share_key(&share.server_name, &share.share_name)),
            label: None,
            set,
        };
        let opt_outs = self
            .direct_connection_opt_outs
            .iter()
            .map(|share| choice("opt-out", share, json!(null)));
        let parent_rows = self
            .parent_row_overrides
            .iter()
            .map(|row| choice("parent-row", row.share(), json!(row)));
        rows.chain(opt_outs).chain(parent_rows).collect()
    }
}

//! The saved servers a server proposal is checked against, as plain facts. The app reads them from its stores, in
//! memory, once per check.
//!
//! Each saved place is a [`ServerDraft`], the spine's own shape, so what a proposal stores as an edit's `previous` is
//! exactly what this read, and the checks compare like with like.

use cmdr_main_db::proposals::ServerDraft;
use cmdr_main_db::types::DraftProtocol;
use cmdr_saved_servers::S3ProviderChoice;

/// Every saved server, one per saved-listing row.
#[derive(Debug, Clone, Default)]
pub struct SavedServers {
    /// The rows, in the listing's order.
    pub rows: Vec<SavedRow>,
}

/// One saved-listing row: an SFTP or WebDAV account, an S3 account, an NFS server, or an SMB host.
#[derive(Debug, Clone)]
pub struct SavedRow {
    /// The row's id in the servers listing.
    pub id: String,
    /// What the Servers list calls it, a stand-in (an address) included: what a new name mustn't wear.
    pub name: String,
    /// Its protocol, in the spine's words.
    pub protocol: DraftProtocol,
    /// The places under it, each by the id `list_volumes` shows.
    pub places: Vec<SavedPlaceDraft>,
    /// SMB: the host's address and port, its identity. Present even with no share saved.
    pub smb_host: Option<(String, u16)>,
    /// S3: the endpoint and key a new bucket place under this account is keyed by.
    pub s3_account: Option<(S3ProviderChoice, String)>,
}

/// One saved place, as a draft of its editable fields and its address.
#[derive(Debug, Clone)]
pub struct SavedPlaceDraft {
    /// The place's id, as `list_volumes` shows it.
    pub volume_id: String,
    /// Its fields and address, as the spine stores a server.
    pub draft: ServerDraft,
}

impl SavedServers {
    /// The row and place a saved place's id names.
    pub fn place(&self, volume_id: &str) -> Option<(&SavedRow, &SavedPlaceDraft)> {
        self.rows.iter().find_map(|row| {
            row.places
                .iter()
                .find(|place| place.volume_id == volume_id)
                .map(|place| (row, place))
        })
    }

    /// The row with this id.
    pub fn row(&self, id: &str) -> Option<&SavedRow> {
        self.rows.iter().find(|row| row.id == id)
    }
}

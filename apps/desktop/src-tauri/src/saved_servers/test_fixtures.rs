//! Saved entries the servers suites share, and the listing over them as the app reads it.

use cmdr_saved_servers::SavedServer;

pub(crate) use crate::network::testing::saved_entries::{find, sftp_entry, share_row, webdav_entry};

/// The listing over manual entries alone, with no share history and nothing
/// discovered: the stores come in as arguments, so no cell races another over
/// the process-global copies.
pub(crate) fn listing_of(manual: Vec<crate::network::manual_servers::ManualServerEntry>) -> Vec<SavedServer> {
    super::listing(crate::network_host::network().live.registry, manual, Vec::new(), &[])
}

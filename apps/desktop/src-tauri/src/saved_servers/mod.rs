//! The servers and shares the user saved, below every caller: the server
//! commands (`commands::servers`, thin IPC over this) and Ask Cmdr
//! (`tools::connect`) read, save, edit, and dial them through the same
//! functions. Module map and must-knows: `CLAUDE.md`.

mod dial;
pub(crate) mod nfs_places;
mod s3_places;
mod saved;
mod saves;
pub(crate) mod smb_hosts;
pub(crate) mod target_ids;

#[cfg(test)]
pub(crate) mod test_fixtures;

pub(crate) use dial::{SavedPlaceDial, cancel_connect, connect_saved_place, sign_in_to_saved_place};
pub(crate) use saved::{SavedEntry, saved_by_id, set_pinned};
pub(crate) use saves::{PlaceEdit, save_edit, save_place_edit, save_target};

// What `network` needs too, so it lives there: the listing with its wire types, and how a
// connect ended.
pub use crate::network::saved_listing::{SavedServer, ServerNameSource, ServerProtocol, ServerTarget};
pub(crate) use crate::network::saved_listing::{listing, saved_now};
pub use crate::network::server_connect_outcome::{SavedPlaceRefusal, ServerConnectOutcome};
pub(crate) use crate::network::server_connect_outcome::{
    outcome_from_nfs, outcome_from_s3, outcome_from_sftp, outcome_from_webdav,
};
pub(crate) use crate::network::webdav_known_servers::webdav_params;

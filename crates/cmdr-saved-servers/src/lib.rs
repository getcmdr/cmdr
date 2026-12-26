// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! The vocabulary of the servers a person saved: which server to dial ([`ServerTarget`]), a row of the
//! Servers list ([`SavedServer`]), an S3 place's provider and ids, and the rules for a server's name and
//! start folder ([`server_fields`]).
//!
//! Types and pure functions only. The stores, the listing over them, and the dials are the app's
//! (`network/`, `saved_servers/`). Depth: `DETAILS.md`.

mod connect_outcome;
mod listing;
mod s3_place;
pub mod server_fields;
mod ssh_host;
mod target_ids;

pub use connect_outcome::{
    DirectOffScope, SavedPlaceDial, SavedPlaceRefusal, ServerConnectOutcome, SftpHostKeyIdentity,
};
pub use listing::{SavedPlace, SavedServer, ServerNameSource, ServerProtocol, ServerTarget};
pub use s3_place::{KnownS3Place, S3ProviderChoice, s3_account_id, s3_place, s3_place_id};
pub use ssh_host::{SshHost, SshProxy};
pub use target_ids::{nfs_server_id, place_id, webdav_params};

#![warn(unused_crate_dependencies)]
#![deny(missing_docs)]

//! Everything Cmdr says to an NFSv3 server: our own user-space client, so a
//! `secure` export opens with no root and no OS mount.

#[cfg(test)]
use cmdr_nfs as _;

pub(crate) mod dial;
pub(crate) mod errors;
#[cfg(feature = "fuzzing")]
pub mod fuzzing;
pub(crate) mod params;
pub(crate) mod proto;
pub(crate) mod transport;
pub(crate) mod volume;
pub(crate) mod xdr;

pub use errors::NfsConnectError;
pub use params::{NfsConnectionParams, NfsIdentity, NfsServer};
pub use volume::{NfsIdentityGuess, NfsIdentitySource, NfsVolume, connect_nfs_volume, guess_identity, list_exports};

/// The Docker fixture's connection helpers, for the app's NFS suites. Exists
/// only under the `testing` feature.
#[cfg(feature = "testing")]
pub use volume::testing;

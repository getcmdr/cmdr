//! Where a tool's place lives: the vocabulary every path-addressed tool speaks, and the
//! one pure resolver they share.
//!
//! - **[`Location`]**: a `(volume_id, path)` pair, navigation's currency. A bare path is
//!   ambiguous (the same text can name a folder on the local disk, an SMB share, or an
//!   MTP device), so pairing it with a mandatory `volume_id` makes "a path without a
//!   volume" unrepresentable. It lives in `cmdr-fs`, since `main.db` stores places too.
//! - **`resolve.rs`**: [`resolve()`] places a [`LocationInput`] on a volume over
//!   [`VolumeFacts`], the in-memory snapshot a host gathers (the app's
//!   `location/facts.rs`, through the `VolumeFacts` seam), plus [`volume_root`], the one
//!   root rule.
//! - **`miss.rs`**: a miss as a tool result ([`LocationMissResult`]), an `Ok`, ❌ never a
//!   failure.
//! - **`same_share.rs`** over **`share_identity.rs`**: which volumes are proven one share,
//!   and which of them may answer for another.
//! - **`store_path.rs`**: an app path in a volume's importance store, and back.
//! - **`walk.rs`**: [`physical_place()`], the one walk from a request's path to where it physically is.
//! - **`kind.rs`**: [`VolumeKind`] and [`connection_state_token`], the wire words.
//!
//! The contract: `apps/desktop/src-tauri/src/tools/DETAILS.md` § The location contract.

mod kind;
mod miss;
mod resolve;
mod same_share;
mod share_identity;
mod store_path;
pub(crate) mod walk;

pub use kind::{VolumeKind, connection_state_token};
pub use miss::{LocationMissResult, MissToken, volume_not_connected};
pub use resolve::{
    IndexSources, LocationInput, LocationMiss, NearbyVolume, ResolvedLocation, RootSources, VolumeFact, VolumeFacts,
    resolve, volume_root,
};
pub use same_share::Via;
pub use share_identity::{ServerGuidFact, ShareIdentity};
pub use store_path::{from_store_path, to_store_path};
pub use walk::{PlaceStop, RequestSteps, physical_place, request_steps};

pub use cmdr_fs::location::Location;

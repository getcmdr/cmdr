// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! The volumes a run holds, by id, and which one serves a path: [`VolumeManager`]. Which volumes there are
//! at all: [`discovery`].
//!
//! Nothing here is global: a host makes the registry and hands it what its routes read
//! ([`RouteSources`]). The app keeps its one instance in `volume_registry.rs`.
//!
//! See `CLAUDE.md` for must-knows and `DETAILS.md` for the map.

pub mod discovery;
mod registry;

#[cfg(any(test, feature = "testing"))]
pub use registry::testing;
pub use registry::{
    ArchiveWritability, ArrivalOnReconnect, RegisterOutcome, RootMove, RootRemoval, RootReplacement, RouteSources,
    SfxProbeVerdict, StaleRootOutcome, VolumeManager, app_path_routes_in_folder, app_path_routes_over_its_parent,
    connection_news, is_stale_mount, volume_holds_real_repos,
};
